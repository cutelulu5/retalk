//! Verified model files only. No screenshots, user input or credentials.
use super::OcrError;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use tempfile::NamedTempFile;

struct Asset {
    name: &'static str,
    sha256: &'static str,
    size: usize,
    url: &'static str,
}

const DET: Asset = Asset {
    name: "det.onnx",
    sha256: "d73e0058b7a8086bbd57f3d10b8bcd4ff95363f67e06e2762b5e814fe9c9410e",
    size: 9_880_512,
    url: "https://huggingface.co/PaddlePaddle/PP-OCRv6_small_det_onnx/resolve/28fe5895c24fd108c19eb3e8479f4ab385fbfc62/inference.onnx",
};
const REC: Asset = Asset {
    name: "rec.onnx",
    sha256: "5435fd747c9e0efe15a96d0b378d5bd157e9492ed8fd80edf08f30d02fa24634",
    size: 21_159_378,
    url: "https://huggingface.co/PaddlePaddle/PP-OCRv6_small_rec_onnx/resolve/b8f84f0b80c529de40b4fbb3544b84fa7233a513/inference.onnx",
};
const KEYS: Asset = Asset {
    name: "keys.txt",
    sha256: "b5f2bfe2bdd9448429e3e82b51c789775d9b42f2403d082b00662eb77e401c5d",
    size: 74_947,
    url: "https://huggingface.co/PaddlePaddle/PP-OCRv6_small_rec_onnx/resolve/b8f84f0b80c529de40b4fbb3544b84fa7233a513/inference.yml",
};
const YAML_SIZE: usize = 150_579;
const YAML_SHA256: &str = "ab078671bb49f06228eadccd34f1bb501e157f7a047095ffb943ba81512c77d1";

pub fn model_directory() -> Result<PathBuf, OcrError> {
    // Portable packages can be launched from a read-only directory. Use
    // adjacent files in place only if the complete set matches our pins.
    if let Some((dir, _)) = bundled_files() {
        return Ok(dir);
    }
    cache_directory()
}

fn cache_directory() -> Result<PathBuf, OcrError> {
    let root = dirs::data_local_dir().ok_or(OcrError::Storage)?;
    Ok(root.join("ocr-models").join("ppocrv6-small"))
}

fn bundled_files() -> Option<(PathBuf, Files)> {
    let exe = std::env::current_exe().ok()?;
    let bin = exe.parent()?;
    let locations = [
        bin.join("ocr-models/ppocrv6-small"),
        #[cfg(target_os = "linux")]
        bin.parent().unwrap_or(bin).join("share/retalk/ocr-models/ppocrv6-small"),
    ];
    locations.into_iter().find_map(|dir| {
        let files = Files::cached(&dir)?;
        Some((dir, files))
    })
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

impl Asset {
    fn valid(&self, data: &[u8]) -> bool {
        data.len() == self.size && digest(data) == self.sha256
    }

    fn local(&self, dir: &Path) -> Option<Vec<u8>> {
        let path = dir.join(self.name);
        let info = path.symlink_metadata().ok()?;
        if !info.is_file() || info.len() != self.size as u64 {
            return None;
        }
        let mut data = Vec::with_capacity(self.size);
        File::open(path)
            .ok()?
            .take(self.size as u64 + 1)
            .read_to_end(&mut data)
            .ok()?;
        self.valid(&data).then_some(data)
    }

    fn download(&self) -> Result<Vec<u8>, OcrError> {
        let response = reqwest::blocking::Client::builder()
            .https_only(true)
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(180))
            .build()
            .and_then(|client| client.get(self.url).send())
            .and_then(|response| response.error_for_status())
            .map_err(|_| OcrError::Download)?;
        let dictionary = self.name == KEYS.name;
        let size = if dictionary { YAML_SIZE } else { self.size };
        let mut data = Vec::with_capacity(size);
        response
            .take(size as u64 + 1)
            .read_to_end(&mut data)
            .map_err(|_| OcrError::Download)?;
        if data.len() != size {
            return Err(OcrError::Integrity);
        }
        if dictionary {
            // Only parse the exact pinned upstream document, preserving label order.
            if digest(&data) != YAML_SHA256 {
                return Err(OcrError::Integrity);
            }
            let yaml: serde_yaml::Value =
                serde_yaml::from_slice(&data).map_err(|_| OcrError::Integrity)?;
            let labels = yaml["PostProcess"]["character_dict"]
                .as_sequence()
                .ok_or(OcrError::Integrity)?;
            data.clear();
            for label in labels {
                data.extend_from_slice(label.as_str().ok_or(OcrError::Integrity)?.as_bytes());
                data.push(b'\n');
            }
        }
        Ok(data)
    }

    fn ensure(
        &self,
        dir: &Path,
        fetch: &mut impl FnMut(&Asset) -> Result<Vec<u8>, OcrError>,
    ) -> Result<Vec<u8>, OcrError> {
        if let Some(bytes) = self.local(dir) {
            return Ok(bytes);
        }
        let data = fetch(self)?;
        if !self.valid(&data) {
            return Err(OcrError::Integrity);
        }
        let mut temp = NamedTempFile::new_in(dir).map_err(|_| OcrError::Storage)?;
        temp.write_all(&data)
            .and_then(|_| temp.as_file().sync_all())
            .map_err(|_| OcrError::Storage)?;
        temp.persist(dir.join(self.name))
            .map_err(|_| OcrError::Storage)?;
        Ok(data)
    }
}

pub(super) struct Files {
    pub det: Vec<u8>,
    pub rec: Vec<u8>,
    pub keys: Vec<u8>,
}

impl Files {
    fn cached(dir: &Path) -> Option<Self> {
        Some(Self {
            det: DET.local(dir)?,
            rec: REC.local(dir)?,
            keys: KEYS.local(dir)?,
        })
    }

    pub fn available() -> Result<Option<Self>, OcrError> {
        if let Some((_, files)) = bundled_files() {
            return Ok(Some(files));
        }
        Ok(Self::cached(&cache_directory()?))
    }

    pub fn prepare() -> Result<Self, OcrError> {
        if let Some(files) = Self::available()? {
            return Ok(files);
        }
        if std::env::var_os("RETALK_OCR_OFFLINE").is_some() {
            return Err(OcrError::Offline);
        }
        // Never modify package-owned files.
        let dir = cache_directory()?;
        fs::create_dir_all(&dir).map_err(|_| OcrError::Storage)?;
        // Leave the lock file in place so waiting processes always lock the same inode.
        let lock = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(dir.join(".download.lock"))
            .map_err(|_| OcrError::Storage)?;
        lock.lock().map_err(|_| OcrError::Storage)?;
        // Recheck each file under the lock in case another process finished.
        Ok(Self {
            det: DET.ensure(&dir, &mut Asset::download)?,
            rec: REC.ensure(&dir, &mut Asset::download)?,
            keys: KEYS.ensure(&dir, &mut Asset::download)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pins_match_the_documented_release() {
        let sources = include_str!("../../../../assets/ppocrv6-small/README.md");
        for asset in [&DET, &REC, &KEYS] {
            let line = format!("{}  {}", asset.sha256, asset.name);
            assert!(
                sources.lines().any(|s| s == line),
                "unexpected {}",
                asset.name
            );
        }
    }

    #[test]
    fn repair_only_bad_files_and_never_publish_unverified_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let asset = Asset {
            name: "test",
            url: "",
            size: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        };
        fs::write(dir.join("test"), b"bad").unwrap();
        assert_eq!(
            asset.ensure(dir, &mut |_| Ok(b"xyz".to_vec())),
            Err(OcrError::Integrity)
        );
        assert_eq!(fs::read(dir.join("test")).unwrap(), b"bad");
        assert_eq!(
            asset.ensure(dir, &mut |_| Err(OcrError::Download)),
            Err(OcrError::Download)
        );
        assert_eq!(
            asset.ensure(dir, &mut |_| Ok(b"abc".to_vec())).unwrap(),
            b"abc"
        );
        assert_eq!(
            asset
                .ensure(dir, &mut |_| panic!("cached files must not go online"))
                .unwrap(),
            b"abc"
        );
        assert_eq!(dir.read_dir().unwrap().count(), 1);
    }
}
