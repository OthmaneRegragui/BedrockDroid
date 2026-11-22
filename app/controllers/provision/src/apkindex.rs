use crate::ProvisionError;
use std::io::Read;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApkPackage {
    pub name: String,
    pub version: String,
    pub size: u64,
    pub dependencies: Vec<String>,
    pub provides: Vec<String>,
}

impl ApkPackage {
    #[must_use]
    pub fn filename(&self) -> String {
        format!("{}-{}.apk", self.name, self.version)
    }
}

#[derive(Debug, Clone, Default)]
pub struct ApkIndex {
    pub packages: Vec<ApkPackage>,
    pub signature_keys: Vec<String>,
}

impl ApkIndex {
    #[must_use]
    pub fn package(&self, name: &str) -> Option<&ApkPackage> {
        self.packages.iter().find(|package| package.name == name)
    }
}

/// Parse an Alpine `APKINDEX.tar.gz` from memory.
pub fn parse_tar_gz(bytes: &[u8]) -> Result<ApkIndex, ProvisionError> {
    let decoder = flate2::read::MultiGzDecoder::new(bytes);
    let mut archive = tar::Archive::new(decoder);
    let mut index_text = None;
    let mut signature_keys = Vec::new();

    let entries = archive.entries().map_err(|error| ProvisionError::Archive {
        path: "APKINDEX.tar.gz".into(),
        details: error.to_string(),
    })?;
    for entry in entries {
        let mut entry = entry.map_err(|error| ProvisionError::Archive {
            path: "APKINDEX.tar.gz".into(),
            details: error.to_string(),
        })?;
        let path = entry
            .path()
            .map_err(|error| ProvisionError::Archive {
                path: "APKINDEX.tar.gz".into(),
                details: error.to_string(),
            })?
            .to_string_lossy()
            .into_owned();
        let file_name = path.rsplit('/').next().unwrap_or(&path).to_owned();
        if file_name == "APKINDEX" {
            let mut text = String::new();
            entry
                .read_to_string(&mut text)
                .map_err(|error| ProvisionError::Archive {
                    path: path.clone().into(),
                    details: error.to_string(),
                })?;
            index_text = Some(text);
        } else {
            if let Some(key) = file_name.strip_prefix(".SIGN.RSA.") {
                signature_keys.push(key.to_owned());
            }
            std::io::copy(&mut entry, &mut std::io::sink()).map_err(|error| {
                ProvisionError::Archive {
                    path: path.clone().into(),
                    details: error.to_string(),
                }
            })?;
        }
    }

    let text = index_text.ok_or_else(|| ProvisionError::Archive {
        path: "APKINDEX.tar.gz".into(),
        details: "archive did not contain APKINDEX".to_owned(),
    })?;
    let mut index = parse_text(&text)?;
    index.signature_keys = signature_keys;
    Ok(index)
}

/// Parse the plain-text APKINDEX format.
pub fn parse_text(text: &str) -> Result<ApkIndex, ProvisionError> {
    let mut packages = Vec::new();
    for record in text.split("\n\n") {
        if record.trim().is_empty() {
            continue;
        }
        let mut name = None;
        let mut version = None;
        let mut size = 0u64;
        let mut dependencies = Vec::new();
        let mut provides = Vec::new();
        for line in record.lines() {
            let line = line.trim_end_matches('\r');
            let Some((field, value)) = line.split_once(':') else {
                continue;
            };
            match field {
                "P" => name = Some(value.to_owned()),
                "V" => version = Some(value.to_owned()),
                "S" => {
                    size = value.parse::<u64>().map_err(|error| {
                        ProvisionError::Metadata(format!(
                            "invalid APKINDEX size `{value}`: {error}"
                        ))
                    })?;
                }
                "D" => {
                    dependencies = value.split_whitespace().map(str::to_owned).collect();
                }
                "p" => {
                    provides = value.split_whitespace().map(str::to_owned).collect();
                }
                _ => {}
            }
        }
        if let (Some(name), Some(version)) = (name, version) {
            packages.push(ApkPackage {
                name,
                version,
                size,
                dependencies,
                provides,
            });
        }
    }
    if packages.is_empty() {
        return Err(ProvisionError::Metadata(
            "APKINDEX contained no packages".to_owned(),
        ));
    }
    Ok(ApkIndex {
        packages,
        signature_keys: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const INDEX: &str = "C:Q1abc=\nP:qemu-system-x86_64\nV:11.0.3-r0\nA:x86_64\nS:8955442\np:qemu-accel-tcg-x86_64 cmd:qemu-system-x86_64=11.0.3-r0\nD:qemu so:libc.musl-x86_64.so.1\n\nC:Q1def=\nP:qemu\nV:11.0.3-r0\nS:100\n\n";

    #[test]
    fn parses_packages_and_fields() {
        let index = parse_text(INDEX).expect("index");
        assert_eq!(index.packages.len(), 2);
        let qemu = index.package("qemu-system-x86_64").expect("qemu");
        assert_eq!(qemu.version, "11.0.3-r0");
        assert_eq!(qemu.size, 8_955_442);
        assert_eq!(qemu.dependencies[0], "qemu");
        assert_eq!(qemu.filename(), "qemu-system-x86_64-11.0.3-r0.apk");
    }

    #[test]
    fn parses_signed_tarball() {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        {
            let mut builder = tar::Builder::new(&mut gz);
            let mut header = tar::Header::new_gnu();
            header.set_size(0);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, ".SIGN.RSA.test.rsa.pub", &[][..])
                .expect("signature");
            let mut header = tar::Header::new_gnu();
            header.set_size(INDEX.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, "APKINDEX", INDEX.as_bytes())
                .expect("index");
            builder.finish().expect("finish");
        }
        gz.flush().expect("flush");
        let bytes = gz.finish().expect("gz");
        let index = parse_tar_gz(&bytes).expect("parse");
        assert_eq!(index.signature_keys, ["test.rsa.pub"]);
        assert!(index.package("qemu-system-x86_64").is_some());
    }

    #[test]
    fn rejects_empty_index() {
        assert!(parse_text("\n\n").is_err());
    }

    #[test]
    fn reads_multi_member_gzip_index() {
        let mut tar_bytes = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut tar_bytes);
            let mut header = tar::Header::new_gnu();
            header.set_size(0);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, ".SIGN.RSA.test.rsa.pub", &[][..])
                .expect("signature");
            let mut header = tar::Header::new_gnu();
            header.set_size(INDEX.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, "APKINDEX", INDEX.as_bytes())
                .expect("index");
            builder.finish().expect("finish");
        }

        // Alpine publishes the signature block and the index as separate gzip
        // members. A single-member decoder stops before the APKINDEX entry.
        let split = tar_bytes.len().min(1024);
        let mut combined = gzip(&tar_bytes[..split]);
        combined.extend(gzip(&tar_bytes[split..]));

        let index = parse_tar_gz(&combined).expect("multi-member index");
        assert!(index.package("qemu-system-x86_64").is_some());
    }

    fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(bytes).expect("gzip write");
        encoder.finish().expect("gzip finish")
    }
}
