"""Render a synthetic Chinese chat panel to stdout, without desktop access."""
import os
import sys
from PIL import Image, ImageDraw, ImageFont

app, theme, scale, size = sys.argv[1:5]
dark = theme == "dark"
scale = float(scale)


def px(n):
    return round(n * scale)


left, head, details = {"WeChat": (300, 64, 0), "QQ": (276, 60, 214),
                       "Feishu": (360, 84, 320)}[app]
right = left + 660
width = right + details
font = ImageFont.truetype(os.environ.get("RETALK_TEST_FONT",
                          "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc"),
                          px(int(size)), index=2)
im = Image.new("RGB", (px(width), px(720)), "#242424" if dark else "#f5f5f5")
d = ImageDraw.Draw(im)
ink = "white" if dark else "#151515"
panel = "#353535" if dark else "#e5e5e5"
d.rectangle((0, 0, px(left)-1, im.height), fill=panel)
d.rectangle((0, 0, px(66)-1, im.height), fill="#505050")
d.rectangle((px(left), px(552), im.width, im.height), fill=panel)
d.line((px(left), px(head), px(right)-1, px(head)), fill="#999999")
d.text((px(85), px(125)), "其他联系人", font=font, fill=ink)
d.text((px(left+35), px(600)), "输入区草稿", font=font, fill=ink)
if details:
    d.rectangle((px(right), 0, im.width, im.height), fill=panel)
    d.text((px(right+18), px(125)), "群成员名单", font=font, fill=ink)
d.text((px(left+24), px(16)), "张经理", font=font, fill=ink)
messages = ["明天下午三点开会，记得带上项目资料", "好的，我确认一下时间",
            "周五之前能把最新的报价单发给我吗？", "预算是 3500 元，合同编号 A2026",
            "收到，稍后发给你", "会议室改到二楼，别走错了",
            "麻烦把修改后的方案同步给研发同事"]
if sys.argv[5:] == ["next"]:
    messages[-2:] = ["收到，我会按时参加", "辛苦您再确认一下时间"]
for i, text in enumerate(messages):
    own = i % 2 == 1
    length = round(font.getlength(text))
    x = px(right-40)-length if own else px(left+38)
    y = px(104+i*62)
    bubble = "#424242" if dark else "white"
    color = ink
    if own:
        if app == "QQ":
            bubble, color = "#3370ff", "white"
        elif app == "WeChat":
            bubble = "#246339" if dark else "#95ec69"
        else:
            bubble = "#33415b" if dark else "#e1ebff"
    d.rounded_rectangle((x-px(10), y-px(5), x+length+px(10), y+px(int(size)+13)),
                        px(6), fill=bubble)
    d.text((x, y), text, font=font, fill=color)
im.save(sys.stdout.buffer, format="PNG")
