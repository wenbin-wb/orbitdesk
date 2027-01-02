use std::io::Write;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use ed25519_dalek::{Signer as _, SigningKey};
use sha2::{Digest as _, Sha256};

use crate::limits::ComponentLimits;
use crate::manifest::{Manifest, ManifestFile};
use crate::signature::{SignatureEncoding, TrustStore, manifest_signing_message};
use crate::version::Version;

pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

pub fn manifest_for(id: &str, version: &str, files: &[(&str, &[u8])], entry: &str) -> Manifest {
    manifest_for_min_app(id, version, files, entry, "1.0.0")
}

pub fn manifest_for_min_app(
    id: &str,
    version: &str,
    files: &[(&str, &[u8])],
    entry: &str,
    min_app_version: &str,
) -> Manifest {
    Manifest {
        schema_version: 1,
        id: id.to_owned(),
        name: "Offline Component".to_owned(),
        version: Version::parse(version).expect("test version"),
        min_app_version: Version::parse(min_app_version).expect("test min app version"),
        entry: entry.to_owned(),
        description: "A component used by tests".to_owned(),
        files: files
            .iter()
            .map(|(path, bytes)| ManifestFile {
                path: (*path).to_owned(),
                size: bytes.len() as u64,
                sha256: sha256_hex(bytes),
            })
            .collect(),
    }
}

pub fn package(
    manifest: &Manifest,
    payload: &[(&str, &[u8])],
    method: u16,
    descriptor: bool,
) -> Vec<u8> {
    let manifest_raw = manifest.to_json().expect("manifest JSON");
    let mut entries = vec![ZipEntrySpec::new("manifest.json", &manifest_raw, method)];
    for (path, bytes) in payload {
        entries.push(ZipEntrySpec::new(path, bytes, method));
    }
    if descriptor {
        for entry in &mut entries {
            entry.descriptor = true;
        }
    }
    TestZip::new(entries).build()
}

pub struct TestSigner {
    pub key_id: String,
    pub signing_key: SigningKey,
}

pub fn test_signer(seed: u8, key_id: &str) -> TestSigner {
    TestSigner {
        key_id: key_id.to_owned(),
        signing_key: SigningKey::from_bytes(&[seed; 32]),
    }
}

impl TestSigner {
    pub fn public_key(&self) -> [u8; 32] {
        self.signing_key.verifying_key().to_bytes()
    }

    pub fn signature(&self, manifest_raw: &[u8]) -> [u8; 64] {
        self.signing_key
            .sign(&manifest_signing_message(manifest_raw))
            .to_bytes()
    }
}

pub fn trust_with(signer: &TestSigner) -> TrustStore {
    let mut trust = TrustStore::new();
    trust
        .add_key(
            &signer.key_id,
            &signer.public_key(),
            Some("test key"),
            &ComponentLimits::default(),
        )
        .expect("add test key");
    trust
}

pub fn signature_json(
    signer: &TestSigner,
    manifest_raw: &[u8],
    issued_at: u64,
    expires_at: u64,
    encoding: SignatureEncoding,
) -> Vec<u8> {
    let signature = signer.signature(manifest_raw);
    let encoded = match encoding {
        SignatureEncoding::Base64 => BASE64_STANDARD.encode(signature),
        SignatureEncoding::Hex => hex::encode(signature),
    };
    let encoding_name = match encoding {
        SignatureEncoding::Base64 => "base64",
        SignatureEncoding::Hex => "hex",
    };
    serde_json::to_vec(&serde_json::json!({
        "schema_version": 1,
        "algorithm": "ed25519",
        "key_id": signer.key_id,
        "signature": encoded,
        "signature_encoding": encoding_name,
        "issued_at": issued_at,
        "expires_at": expires_at
    }))
    .expect("signature JSON")
}

pub fn signed_package(
    manifest: &Manifest,
    payload: &[(&str, &[u8])],
    signer: &TestSigner,
    issued_at: u64,
    expires_at: u64,
    method: u16,
    descriptor: bool,
) -> Vec<u8> {
    let manifest_raw = manifest.to_json().expect("manifest JSON");
    let signature_raw = signature_json(
        signer,
        &manifest_raw,
        issued_at,
        expires_at,
        SignatureEncoding::Base64,
    );
    let mut entries = vec![
        ZipEntrySpec::new("manifest.json", &manifest_raw, method),
        ZipEntrySpec::new("signature.json", &signature_raw, method),
    ];
    for (path, bytes) in payload {
        entries.push(ZipEntrySpec::new(path, bytes, method));
    }
    if descriptor {
        for entry in &mut entries {
            entry.descriptor = true;
        }
    }
    TestZip::new(entries).build()
}

#[derive(Clone)]
pub struct ZipEntrySpec {
    pub name: Vec<u8>,
    pub data: Vec<u8>,
    pub method: u16,
    pub flags: u16,
    pub external_attrs: u32,
    pub descriptor: bool,
    pub descriptor_signature: bool,
    pub local_crc_override: Option<u32>,
    pub central_crc_override: Option<u32>,
    pub uncompressed_size_override: Option<u32>,
    pub compressed_data_override: Option<Vec<u8>>,
}

impl ZipEntrySpec {
    pub fn new(name: &str, data: &[u8], method: u16) -> Self {
        Self::raw(name.as_bytes().to_vec(), data.to_vec(), method)
    }

    pub fn raw(name: Vec<u8>, data: Vec<u8>, method: u16) -> Self {
        Self {
            name,
            data,
            method,
            flags: 0x0800,
            external_attrs: 0,
            descriptor: false,
            descriptor_signature: true,
            local_crc_override: None,
            central_crc_override: None,
            uncompressed_size_override: None,
            compressed_data_override: None,
        }
    }

    pub fn unix_mode(mut self, mode: u32) -> Self {
        self.external_attrs = mode << 16;
        self
    }

    pub fn flags(mut self, flags: u16) -> Self {
        self.flags = flags;
        self
    }

    fn compressed_data(&self) -> Vec<u8> {
        if let Some(compressed) = &self.compressed_data_override {
            return compressed.clone();
        }
        if self.method == 8 {
            let mut encoder =
                flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(&self.data).expect("deflate input");
            encoder.finish().expect("deflate finish")
        } else {
            self.data.clone()
        }
    }
}

pub struct TestZip {
    pub entries: Vec<ZipEntrySpec>,
    pub comment: Vec<u8>,
}

impl TestZip {
    pub fn new(entries: Vec<ZipEntrySpec>) -> Self {
        Self {
            entries,
            comment: Vec::new(),
        }
    }

    pub fn build(&self) -> Vec<u8> {
        let mut archive = Vec::new();
        let mut central = Vec::new();
        for entry in &self.entries {
            let local_offset =
                u32::try_from(archive.len()).expect("test archive local offset fits u32");
            let flags = if entry.descriptor {
                entry.flags | 0x0008
            } else {
                entry.flags
            };
            let compressed = entry.compressed_data();
            let crc = entry
                .central_crc_override
                .unwrap_or_else(|| crc32fast::hash(&entry.data));
            let compressed_size =
                u32::try_from(compressed.len()).expect("test archive compressed size fits u32");
            let uncompressed_size = entry
                .uncompressed_size_override
                .unwrap_or_else(|| u32::try_from(entry.data.len()).expect("test size fits u32"));
            let local_crc = if entry.descriptor {
                0
            } else {
                entry.local_crc_override.unwrap_or(crc)
            };
            let local_compressed_size = if entry.descriptor { 0 } else { compressed_size };
            let local_uncompressed_size = if entry.descriptor {
                0
            } else {
                uncompressed_size
            };
            let name_len = u16::try_from(entry.name.len()).expect("test name length fits u16");

            archive.extend_from_slice(&0x0403_4b50_u32.to_le_bytes());
            archive.extend_from_slice(&20_u16.to_le_bytes());
            archive.extend_from_slice(&flags.to_le_bytes());
            archive.extend_from_slice(&entry.method.to_le_bytes());
            archive.extend_from_slice(&0_u16.to_le_bytes());
            archive.extend_from_slice(&0_u16.to_le_bytes());
            archive.extend_from_slice(&local_crc.to_le_bytes());
            archive.extend_from_slice(&local_compressed_size.to_le_bytes());
            archive.extend_from_slice(&local_uncompressed_size.to_le_bytes());
            archive.extend_from_slice(&name_len.to_le_bytes());
            archive.extend_from_slice(&0_u16.to_le_bytes());
            archive.extend_from_slice(&entry.name);
            archive.extend_from_slice(&compressed);

            if entry.descriptor {
                if entry.descriptor_signature {
                    archive.extend_from_slice(&0x0807_4b50_u32.to_le_bytes());
                }
                archive.extend_from_slice(&crc.to_le_bytes());
                archive.extend_from_slice(&compressed_size.to_le_bytes());
                archive.extend_from_slice(&uncompressed_size.to_le_bytes());
            }

            central.extend_from_slice(&0x0201_4b50_u32.to_le_bytes());
            central.extend_from_slice(&0x0314_u16.to_le_bytes());
            central.extend_from_slice(&20_u16.to_le_bytes());
            central.extend_from_slice(&flags.to_le_bytes());
            central.extend_from_slice(&entry.method.to_le_bytes());
            central.extend_from_slice(&0_u16.to_le_bytes());
            central.extend_from_slice(&0_u16.to_le_bytes());
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&compressed_size.to_le_bytes());
            central.extend_from_slice(&uncompressed_size.to_le_bytes());
            central.extend_from_slice(&name_len.to_le_bytes());
            central.extend_from_slice(&0_u16.to_le_bytes());
            central.extend_from_slice(&0_u16.to_le_bytes());
            central.extend_from_slice(&0_u16.to_le_bytes());
            central.extend_from_slice(&0_u16.to_le_bytes());
            central.extend_from_slice(&entry.external_attrs.to_le_bytes());
            central.extend_from_slice(&local_offset.to_le_bytes());
            central.extend_from_slice(&entry.name);
        }

        let central_offset =
            u32::try_from(archive.len()).expect("test archive central offset fits u32");
        let central_size =
            u32::try_from(central.len()).expect("test archive central size fits u32");
        let entry_count =
            u16::try_from(self.entries.len()).expect("test archive entry count fits u16");
        let comment_len = u16::try_from(self.comment.len()).expect("test archive comment fits u16");
        archive.extend_from_slice(&central);
        archive.extend_from_slice(&0x0605_4b50_u32.to_le_bytes());
        archive.extend_from_slice(&0_u16.to_le_bytes());
        archive.extend_from_slice(&0_u16.to_le_bytes());
        archive.extend_from_slice(&entry_count.to_le_bytes());
        archive.extend_from_slice(&entry_count.to_le_bytes());
        archive.extend_from_slice(&central_size.to_le_bytes());
        archive.extend_from_slice(&central_offset.to_le_bytes());
        archive.extend_from_slice(&comment_len.to_le_bytes());
        archive.extend_from_slice(&self.comment);
        archive
    }
}
