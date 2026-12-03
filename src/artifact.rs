use crate::config::{Config, Digest as Expected, MIB, Model, Template, invalid, open_file};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Seek};
use std::path::Path;

pub fn verify_bundle(config: &Config) -> io::Result<Vec<File>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(&config.backend_dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let expected = name
            .to_str()
            .and_then(|name| config.backend_files.get(name))
            .ok_or_else(|| invalid("unexpected entry in the backend directory"))?;
        files.push(verify(&entry.path(), *expected, 2 * 1024 * 1024 * 1024)?.0);
    }
    if files.len() != config.backend_files.len() {
        return Err(invalid("backend file missing"));
    }
    Ok(files)
}

pub fn model_footprint(config: &Config, model: &Model) -> io::Result<u64> {
    let overhead = u64::from(model.overhead_mib) * MIB;
    let mut footprint = overhead;
    for artifact in std::iter::once(&model.weights).chain(model.projector.iter()) {
        let len = open_file(&config.models_dir.join(&artifact.file))?
            .metadata()?
            .len();
        if len == 0 {
            return Err(invalid(&format!(
                "GGUF artifact '{}' is empty",
                artifact.file
            )));
        }
        footprint = footprint
            .checked_add(len)
            .ok_or_else(|| invalid("model size overflow"))?;
    }
    if footprint > u64::from(config.memory_budget_mib) * MIB {
        return Err(invalid(&format!(
            "model footprint exceeds memory budget for '{}'. Set memory_budget_mib to at least {} MiB (currently {} MiB). GGUF files account for {} MiB rounded up, plus {} MiB of overhead_mib.",
            model.id,
            footprint.div_ceil(MIB),
            config.memory_budget_mib,
            (footprint - overhead).div_ceil(MIB),
            model.overhead_mib,
        )));
    }
    Ok(footprint)
}

pub fn verify_model(
    dir: &Path,
    model: &Model,
    footprint: u64,
) -> io::Result<(Vec<File>, Template)> {
    let mut left = footprint - u64::from(model.overhead_mib) * MIB;
    let mut files = Vec::new();
    let mut template = model.template;
    for artifact in std::iter::once(&model.weights).chain(model.projector.iter()) {
        let (mut file, len) = verify(&dir.join(&artifact.file), artifact.sha256, left)?;
        let detected = check_gguf(&mut file, len, template == Template::Auto)?;
        if template == Template::Auto {
            template = detected.ok_or_else(|| invalid("No supported chat template detected in the model GGUF. Select a built-in template explicitly"))?;
        }
        files.push(file);
        left -= len;
    }
    if left != 0 {
        return Err(invalid("model footprint changed after sizing"));
    }
    Ok((files, template))
}

fn verify(path: &Path, expected: Expected, max_len: u64) -> io::Result<(File, u64)> {
    let mut file = open_file(path)?;
    let mut hash = Sha256::new();
    let len = file.metadata()?.len();
    if len == 0 || len > max_len {
        return Err(invalid("artifact exceeds its size budget or is empty"));
    }
    let mut buffer = [0_u8; 64 * 1024];
    let mut remaining = len;
    while remaining != 0 {
        let size = (remaining.min(buffer.len() as u64)) as usize;
        file.read_exact(&mut buffer[..size])?;
        hash.update(&buffer[..size]);
        remaining -= size as u64;
    }
    if file.read(&mut buffer[..1])? != 0 || hash.finalize()[..] != expected.0 {
        return Err(invalid("artifact SHA-256 mismatch"));
    }
    file.rewind()?;
    Ok((file, len))
}

// Validate the file header and the metadata envelope before handing it to the native parser.
// Reject split models because a worker might discover shard paths outside this manifest.
fn check_gguf(file: &mut File, len: u64, detect_template: bool) -> io::Result<Option<Template>> {
    let mut reader = BufReader::new(file.take(len.min(128 * 1024 * 1024)));
    if read::<4>(&mut reader)? != *b"GGUF" || u32::from_le_bytes(read(&mut reader)?) != 3 {
        return Err(invalid("expected a little-endian GGUF v3 file"));
    }
    let tensors = number(&mut reader)?;
    let entries = number(&mut reader)?;
    if !(1..=100_000).contains(&tensors) || !(1..=4096).contains(&entries) {
        return Err(invalid("GGUF header exceeds supported counts"));
    }
    let mut keys = std::collections::HashSet::new();
    let mut template = None;
    for _ in 0..entries {
        let len = number(&mut reader)?;
        if !(1..=256).contains(&len) {
            return Err(invalid("invalid GGUF metadata key length"));
        }
        let mut key = vec![0; len as usize];
        reader.read_exact(&mut key)?;
        let read_template = detect_template && key == b"tokenizer.chat_template";
        if !key
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(b))
            || key.starts_with(b"split.")
            || !keys.insert(key)
        {
            return Err(invalid("unsupported or duplicate GGUF metadata key"));
        }
        let kind = u32::from_le_bytes(read(&mut reader)?);
        if kind == 9 {
            let element = u32::from_le_bytes(read(&mut reader)?);
            let count = number(&mut reader)?;
            if count > 1_000_000 || element == 9 || element > 12 {
                return Err(invalid("unsupported GGUF array"));
            }
            if element == 8 {
                for _ in 0..count {
                    skip_value(&mut reader, element, 1)?;
                }
            } else {
                skip_value(&mut reader, element, count)?;
            }
        } else if read_template && kind == 8 {
            let size = number(&mut reader)?;
            if size > 64 * 1024 {
                return Err(invalid("GGUF chat template exceeds 64 KiB"));
            }
            let mut embedded = vec![0; size as usize];
            reader.read_exact(&mut embedded)?;
            let embedded = std::str::from_utf8(&embedded)
                .map_err(|_| invalid("GGUF chat template must be UTF-8"))?;
            template = Template::detect(embedded);
        } else {
            skip_value(&mut reader, kind, 1)?;
        }
    }
    Ok(template)
}

fn read<const N: usize>(reader: &mut impl Read) -> io::Result<[u8; N]> {
    let mut buf = [0; N];
    reader.read_exact(&mut buf)?;
    Ok(buf)
}

fn number(reader: &mut impl Read) -> io::Result<u64> {
    Ok(u64::from_le_bytes(read(reader)?))
}

fn skip_value(reader: &mut impl BufRead, kind: u32, count: u64) -> io::Result<()> {
    let size = match kind {
        0 | 1 | 7 => 1,
        2 | 3 => 2,
        4..=6 => 4,
        8 => number(reader)?,
        10..=12 => 8,
        _ => return Err(invalid("unknown GGUF metadata type")),
    };
    let mut remaining = size
        .checked_mul(count)
        .filter(|&n| n <= 64 * 1024 * 1024)
        .ok_or_else(|| invalid("GGUF metadata exceeds size limit"))?;
    while remaining != 0 {
        let step = (reader.fill_buf()?.len() as u64).min(remaining);
        if step == 0 {
            return Err(invalid("truncated GGUF metadata"));
        }
        reader.consume(step as usize);
        remaining -= step;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_metadata_with_bounds() {
        let mut data = &b"123455"[..];
        assert!(skip_value(&mut data, 4, 1).is_ok());
        assert_eq!(data, b"55");
        assert!(skip_value(&mut data, 10, 1).is_err());
        assert!(skip_value(&mut &b""[..], 8, 1).is_err());
        assert!(skip_value(&mut &b""[..], 9, 0).is_err());
    }
}
