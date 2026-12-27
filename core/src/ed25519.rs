//! Minisign verification. Ed25519 comes from ed25519-dalek; BLAKE2b comes from blake2.

use blake2::digest::{consts::U64, Digest};
use blake2::Blake2b;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};

type Blake2b512 = Blake2b<U64>;

pub fn public_key(seed: &[u8; 32]) -> [u8; 32] {
    SigningKey::from_bytes(seed).verifying_key().to_bytes()
}

pub fn sign(seed: &[u8; 32], message: &[u8]) -> [u8; 64] {
    SigningKey::from_bytes(seed).sign(message).to_bytes()
}

pub fn verify(public: &[u8], message: &[u8], signature: &[u8]) -> bool {
    let Ok(public) = <[u8; 32]>::try_from(public) else {
        return false;
    };
    let Ok(signature) = <[u8; 64]>::try_from(signature) else {
        return false;
    };
    let Ok(key) = VerifyingKey::from_bytes(&public) else {
        return false;
    };
    key.verify(message, &Signature::from_bytes(&signature)).is_ok()
}

pub fn blake2b_512(message: &[u8]) -> [u8; 64] {
    let mut hasher = Blake2b512::new();
    hasher.update(message);
    hasher.finalize().into()
}

const B64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn b64encode(data: &[u8]) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < data.len() {
        let b0 = data[i];
        let b1 = if i + 1 < data.len() { data[i + 1] } else { 0 };
        let b2 = if i + 2 < data.len() { data[i + 2] } else { 0 };
        out.push(B64[(b0 >> 2) as usize] as char);
        out.push(B64[(((b0 & 3) << 4) | (b1 >> 4)) as usize] as char);
        if i + 1 < data.len() {
            out.push(B64[(((b1 & 15) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if i + 2 < data.len() {
            out.push(B64[(b2 & 63) as usize] as char);
        } else {
            out.push('=');
        }
        i += 3;
    }
    out
}

pub fn b64decode(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if bytes.len() % 4 != 0 {
        return None;
    }
    fn val(c: u8) -> Option<u8> {
        match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let pad = bytes[i + 2] == b'=' || bytes[i + 3] == b'=';
        if pad && i + 4 != bytes.len() {
            return None;
        }
        let a = val(bytes[i])?;
        let b = val(bytes[i + 1])?;
        out.push((a << 2) | (b >> 4));
        if bytes[i + 2] == b'=' {
            if bytes[i + 3] != b'=' || (b & 0x0f) != 0 {
                return None;
            }
        } else {
            let c = val(bytes[i + 2])?;
            out.push(((b & 0x0f) << 4) | (c >> 2));
            if bytes[i + 3] == b'=' {
                if (c & 0x03) != 0 {
                    return None;
                }
            } else {
                let d = val(bytes[i + 3])?;
                out.push(((c & 0x03) << 6) | d);
            }
        }
        i += 4;
    }
    Some(out)
}

pub struct ParsedSignature {
    pub alg: [u8; 2],
    pub key_id: [u8; 8],
    pub sig: [u8; 64],
    pub trusted: Vec<u8>,
    pub global_sig: [u8; 64],
}

pub fn parse_public_key(text: &str) -> Result<([u8; 8], [u8; 32]), String> {
    let lines: Vec<&str> = text
        .trim()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let lines = if lines.first().is_some_and(|line| line.starts_with("untrusted comment:")) {
        &lines[1..]
    } else {
        &lines[..]
    };
    if lines.len() != 1 {
        return Err("public key: expected one base64 line".into());
    }
    let Some(raw) = b64decode(lines[0]) else {
        return Err("public key: not base64".into());
    };
    if raw.len() != 42 || &raw[..2] != b"Ed" {
        return Err("public key: not a minisign Ed25519 key".into());
    }
    let mut key_id = [0u8; 8];
    let mut public = [0u8; 32];
    key_id.copy_from_slice(&raw[2..10]);
    public.copy_from_slice(&raw[10..]);
    Ok((key_id, public))
}

pub fn parse_signature(text: &str) -> Result<ParsedSignature, String> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() < 4 || !lines[0].starts_with("untrusted comment:") || !lines[2].starts_with("trusted comment: ") {
        return Err("signature: not a minisign signature file".into());
    }
    let Some(raw) = b64decode(lines[1].trim()) else {
        return Err("signature: not base64".into());
    };
    let Some(global) = b64decode(lines[3].trim()) else {
        return Err("signature: not base64".into());
    };
    if raw.len() != 74 || (&raw[..2] != b"Ed" && &raw[..2] != b"ED") || global.len() != 64 {
        return Err("signature: unsupported minisign signature".into());
    }
    let mut alg = [0u8; 2];
    let mut key_id = [0u8; 8];
    let mut sig = [0u8; 64];
    let mut global_sig = [0u8; 64];
    alg.copy_from_slice(&raw[..2]);
    key_id.copy_from_slice(&raw[2..10]);
    sig.copy_from_slice(&raw[10..]);
    global_sig.copy_from_slice(&global);
    Ok(ParsedSignature {
        alg,
        key_id,
        sig,
        trusted: lines[2]["trusted comment: ".len()..].as_bytes().to_vec(),
        global_sig,
    })
}

pub fn minisign_verify(message: &[u8], signature_text: &str, keys: &[([u8; 8], [u8; 32])]) -> Result<String, String> {
    let parsed = parse_signature(signature_text)?;
    let matches: Vec<[u8; 32]> = keys
        .iter()
        .filter(|(kid, _)| *kid == parsed.key_id)
        .map(|(_, public)| *public)
        .collect();
    if matches.is_empty() {
        return Err("signature: signed by a key this build does not trust".into());
    }
    let hashed;
    let signed: &[u8] = if &parsed.alg == b"ED" {
        hashed = blake2b_512(message);
        &hashed
    } else {
        message
    };
    for public in matches {
        let mut combined = Vec::with_capacity(64 + parsed.trusted.len());
        combined.extend_from_slice(&parsed.sig);
        combined.extend_from_slice(&parsed.trusted);
        if verify(&public, signed, &parsed.sig) && verify(&public, &combined, &parsed.global_sig) {
            return Ok(String::from_utf8_lossy(&parsed.trusted).into_owned());
        }
    }
    Err("signature: invalid (manifest was altered or not signed by the release key)".into())
}

pub fn minisign_sign(message: &[u8], seed: &[u8; 32], key_id: &[u8; 8], trusted_comment: &str) -> String {
    let hashed = blake2b_512(message);
    let sig = sign(seed, &hashed);
    let trusted = trusted_comment.as_bytes();
    let mut combined = Vec::with_capacity(64 + trusted.len());
    combined.extend_from_slice(&sig);
    combined.extend_from_slice(trusted);
    let global_sig = sign(seed, &combined);
    let mut raw = Vec::with_capacity(74);
    raw.extend_from_slice(b"ED");
    raw.extend_from_slice(key_id);
    raw.extend_from_slice(&sig);
    format!(
        "untrusted comment: signature from memthena test key\n{}\ntrusted comment: {}\n{}\n",
        b64encode(&raw),
        trusted_comment,
        b64encode(&global_sig)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const PYTHON_SIG: &str = "untrusted comment: signature from memthena test key\nRUQBAgMEBQYHCE/fTGZh8Jmi2zm6B2ywFpopzhnwLowv5svjoVl44AQbHvW5/7KsJS7agtr4X3UOugB0xu5E9X1FHwRyVzb5kgI=\ntrusted comment: memthena-update test\nUDv0qLNg6K0YLEW6im/nVRn3BigxiOdrXA3L+QFgmOnAzApVXvFFX6LMxn5oXElhMPjvM+0NvVRb6Ln/S0/UCw==\n";

    #[test]
    fn rfc8032_empty_message() {
        let seed = hex32("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60");
        let public = public_key(&seed);
        assert_eq!(hex(&public), "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a");
        let sig = sign(&seed, b"");
        assert_eq!(
            hex(&sig),
            "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"
        );
        assert!(verify(&public, b"", &sig));
    }

    #[test]
    fn minisign_known_good_and_tampered() {
        let seed = hex32("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60");
        let public = public_key(&seed);
        let key_id = [1u8, 2, 3, 4, 5, 6, 7, 8];
        let message = b"{\"hello\":\"world\"}\n";
        let signed = minisign_sign(message, &seed, &key_id, "memthena-update test");
        assert_eq!(signed, PYTHON_SIG);
        assert_eq!(
            minisign_verify(message, PYTHON_SIG, &[(key_id, public)]).unwrap(),
            "memthena-update test"
        );
        assert!(minisign_verify(b"tampered", PYTHON_SIG, &[(key_id, public)]).is_err());
        let mut bad = PYTHON_SIG.as_bytes().to_vec();
        let flip = bad.iter().position(|b| *b == b'R').unwrap();
        bad[flip] = b'S';
        let bad = String::from_utf8(bad).unwrap();
        assert!(minisign_verify(message, &bad, &[(key_id, public)]).is_err());
    }

    #[test]
    fn blake2b_empty() {
        assert_eq!(
            hex(&blake2b_512(b"")),
            "786a02f742015903c6c6fd852552d272912f4740e15847618a86e217f71f5419d25e1031afee585313896444934eb04b903a685b1448b755d56f701afe9be2ce"
        );
    }

    fn hex32(text: &str) -> [u8; 32] {
        let mut out = [0u8; 32];
        for i in 0..32 {
            out[i] = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).unwrap();
        }
        out
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }
}
