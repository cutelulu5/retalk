//! Only inspect the foreground process. Never read accessible names, window
//! contents or surrounding controls to guess which text might be a draft.
use crate::{ActiveWindowInfo, InputSnapshot, PlatformResult, ScreenRect};
use dbus::{
    blocking::{stdintf::org_freedesktop_dbus::Properties, Connection, Proxy},
    strings::BusName,
    Path,
};
use std::{collections::HashMap, time::{Duration, Instant}};

type Object = (String, Path<'static>);
type Node<'a> = Proxy<'a, &'a Connection>;
const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const TEXT: &str = "org.a11y.atspi.Text";
const ROOT: &str = "/org/a11y/atspi/accessible/root";
const TIMEOUT: Duration = Duration::from_millis(100);
// AtspiStateType and AtspiRole from at-spi2-core.
const FOCUSED: u32 = 1 << 12;
const EDITABLE: u32 = 1 << 7;
const PASSWORD_TEXT: u32 = 40;
const TERMINAL: u32 = 60;
const TEXT_ROLE: u32 = 61;
const ENTRY: u32 = 79;
const DOCUMENT_TEXT: u32 = 94;
const DOCUMENT_WEB: u32 = 95;

fn connect() -> Option<Connection> {
    let session = Connection::new_session().ok()?;
    let bus = session.with_proxy("org.a11y.Bus", "/org/a11y/bus", TIMEOUT);
    let (address,): (String,) = bus.method_call("org.a11y.Bus", "GetAddress", ()).ok()?;
    Connection::new_address(&address).ok()
}

fn state(node: &Node<'_>) -> Option<u32> {
    let (states,): (Vec<u32>,) = node.method_call(ACCESSIBLE, "GetState", ()).ok()?;
    states.first().copied()
}

fn focused(conn: &Connection, pid: u32) -> Option<Node<'_>> {
    let deadline = Instant::now() + Duration::from_millis(250);
    let registry = conn.with_proxy("org.a11y.atspi.Registry", ROOT, TIMEOUT);
    let (apps,): (Vec<Object>,) = registry.method_call(ACCESSIBLE, "GetChildren", ()).ok()?;
    let daemon = conn.with_proxy("org.freedesktop.DBus", "/org/freedesktop/DBus", TIMEOUT);
    for (bus, path) in apps {
        if Instant::now() >= deadline { break; }
        let Ok((owner,)) = daemon.method_call::<(u32,), _, _, _>(
            "org.freedesktop.DBus", "GetConnectionUnixProcessID", (&bus,),
        ) else { continue };
        if owner != pid { continue; }
        let name = BusName::new(bus.clone()).ok()?;
        let app = conn.with_proxy(name.clone(), path.clone(), TIMEOUT);
        // GetMatches takes two state words, four role words, and matching
        // rules. Ask for FOCUSED alone so password fields can be rejected.
        let rule = (
            vec![FOCUSED as i32, 0], 1i32, HashMap::<String, String>::new(), 0i32,
            vec![0i32; 4], 0i32, Vec::<String>::new(), 0i32, false,
        );
        let matches: Result<(Vec<Object>,), _> = app.method_call(
            "org.a11y.atspi.Collection", "GetMatches", (rule, 1u32, 1i32, true),
        );
        if let Ok((objects,)) = matches {
            if let Some((_, path)) = objects.into_iter().find(|(id, _)| *id == bus) {
                return Some(conn.with_proxy(name, path, TIMEOUT));
            }
        }
        // Qt bridges may expose Accessible and Text without Collection.
        // Bound both the work and elapsed time, even on large widget trees.
        let mut stack = vec![path];
        for _ in 0..128 {
            if Instant::now() >= deadline { break; }
            let Some(path) = stack.pop() else { break };
            let node = conn.with_proxy(name.clone(), path, TIMEOUT);
            if state(&node).is_some_and(|s| s & FOCUSED != 0) {
                return Some(node);
            }
            let children: Result<(Vec<Object>,), _> =
                node.method_call(ACCESSIBLE, "GetChildren", ());
            if let Ok((children,)) = children {
                stack.extend(children.into_iter().filter(|(id, _)| *id == bus)
                    .rev().take(128).map(|(_, path)| path));
            }
        }
    }
    None
}

fn extents(node: &Node<'_>, win: &ActiveWindowInfo) -> Option<ScreenRect> {
    let ((x, y, w, h),): ((i32, i32, i32, i32),) =
        node.method_call("org.a11y.atspi.Component", "GetExtents", (0u32,)).ok()?;
    let rect = ScreenRect { x, y, width: w.try_into().ok()?, height: h.try_into().ok()? };
    super::desktop::intersection(rect.logical(win.scale_factor), win.rect)
}

fn caret(node: &Node<'_>, offset: i32, count: i32, win: &ActiveWindowInfo) -> Option<ScreenRect> {
    if count == 0 { return None; }
    let (x, y, width, height): (i32, i32, i32, i32) = node.method_call(
        TEXT, "GetCharacterExtents", (offset.min(count - 1), 0u32),
    ).ok()?;
    let x = if offset == count { x.checked_add(width)? } else { x };
    let rect = ScreenRect { x, y, width: 1, height: height.try_into().ok()? };
    super::desktop::intersection(rect.logical(win.scale_factor), win.rect)
}

fn read_range(node: &Node<'_>, start: i32, end: i32) -> PlatformResult<Option<String>> {
    if start == end { return Ok(Some(String::new())); }
    let result: Result<(String,), _> = node.method_call(TEXT, "GetText", (start, end));
    let text = match result {
        Ok((text,)) => text,
        // A bridge can provide caret metadata but no actual text method.
        // Only unsupported calls are eligible for the keyboard fallback.
        Err(e) if matches!(e.name(), Some(
            "org.freedesktop.DBus.Error.UnknownMethod" | "org.freedesktop.DBus.Error.NotSupported"
        )) => return Ok(None),
        Err(_) => return Err("无法读取当前输入框，请重新触发".into()),
    };
    // GTK uses Unicode scalar offsets and some Qt bridges count UTF-16 units.
    let n = (end - start) as usize;
    if text.chars().count() != n && text.encode_utf16().count() != n {
        return Err("输入框内容发生变化，请重新触发".into());
    }
    Ok(Some(text))
}

/// None means no native editor interface. A known protected or read-only
/// control must never fall through to simulated Copy.
pub(super) fn probe(pid: u32, win: &ActiveWindowInfo) -> PlatformResult<Option<InputSnapshot>> {
    let Some(conn) = connect() else { return Ok(None) };
    let Some(node) = focused(&conn, pid) else { return Ok(None) };
    let (role,): (u32,) = node.method_call(ACCESSIBLE, "GetRole", ())
        .map_err(|_| "无法确认输入框类型")?;
    if matches!(role, PASSWORD_TEXT | TERMINAL) {
        return Err("不支持在密码框或终端中使用".into());
    }
    let flags = state(&node).ok_or("无法确认输入框状态")?;
    if flags & FOCUSED == 0 { return Err("输入焦点已变化，请重新触发".into()); }
    if flags & EDITABLE == 0 {
        if matches!(role, TEXT_ROLE | ENTRY | DOCUMENT_TEXT | DOCUMENT_WEB) {
            return Err("请将光标放入可编辑的输入框".into());
        }
        return Ok(None);
    }
    let (Ok(count), Ok(offset)) = (
        node.get::<i32>(TEXT, "CharacterCount"), node.get::<i32>(TEXT, "CaretOffset"),
    ) else { return Ok(None) };
    if !(0..=count).contains(&offset) { return Ok(None); }
    let Some(mut text) = read_range(&node, 0, offset)? else { return Ok(None) };
    let Some(after) = read_range(&node, offset, count)? else { return Ok(None) };
    text.push_str(&after);
    if !state(&node).is_some_and(|s| s & (EDITABLE | FOCUSED) == (EDITABLE | FOCUSED))
        || node.get::<i32>(TEXT, "CharacterCount").ok() != Some(count)
        || node.get::<i32>(TEXT, "CaretOffset").ok() != Some(offset)
    {
        return Err("输入框内容发生变化，请重新触发".into());
    }
    Ok(Some(InputSnapshot {
        text,
        editor_id: Some(format!("{}{}", node.destination, node.path)),
        bounds: extents(&node, win),
        caret: caret(&node, offset, count, win),
    }))
}
