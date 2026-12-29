use std::env;
use std::fs;
use std::path::PathBuf;

fn push_res_record(
    buf: &mut Vec<u8>,
    res_type: u16,
    res_id: u16,
    mem_flags: u16,
    lang_id: u16,
    data: &[u8],
) {
    buf.extend_from_slice(&(data.len() as u32).to_le_bytes());
    buf.extend_from_slice(&32u32.to_le_bytes());
    buf.extend_from_slice(&0xFFFFu16.to_le_bytes());
    buf.extend_from_slice(&res_type.to_le_bytes());
    buf.extend_from_slice(&0xFFFFu16.to_le_bytes());
    buf.extend_from_slice(&res_id.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    buf.extend_from_slice(&mem_flags.to_le_bytes());
    buf.extend_from_slice(&lang_id.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes()); // Version
    buf.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    buf.extend_from_slice(data);
    while buf.len() % 4 != 0 {
        buf.push(0);
    }
}

fn align4(buf: &mut Vec<u8>) {
    while buf.len() % 4 != 0 {
        buf.push(0);
    }
}

fn to_utf16_nul(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity((s.len() + 1) * 2);
    for u in s.encode_utf16() {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn build_version_block(
    key: &str,
    w_type: u16,
    value_len_field: u16,
    value_bytes: &[u8],
    children: &[Vec<u8>],
) -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(&0u16.to_le_bytes()); // wLength placeholder
    buf.extend_from_slice(&value_len_field.to_le_bytes());
    buf.extend_from_slice(&w_type.to_le_bytes());
    buf.extend_from_slice(&to_utf16_nul(key));
    if !value_bytes.is_empty() {
        align4(&mut buf);
        buf.extend_from_slice(value_bytes);
    }
    for child in children {
        align4(&mut buf);
        buf.extend_from_slice(child);
    }
    let len = buf.len() as u16;
    buf[0..2].copy_from_slice(&len.to_le_bytes());
    buf
}

fn build_string_entry(key: &str, value: &str) -> Vec<u8> {
    let val_bytes = to_utf16_nul(value);
    let val_wchars = (val_bytes.len() / 2) as u16;
    build_version_block(key, 1, val_wchars, &val_bytes, &[])
}

fn parse_version_tuple(version: &str) -> (u16, u16, u16, u16) {
    let mut parts = version.split('.').map(|p| {
        let digits: String = p.chars().take_while(|c| c.is_ascii_digit()).collect();
        digits.parse::<u16>().unwrap_or(0)
    });
    let major = parts.next().unwrap_or(0);
    let minor = parts.next().unwrap_or(0);
    let patch = parts.next().unwrap_or(0);
    (major, minor, patch, 0)
}

fn build_version_info_bytes(version: &str) -> Vec<u8> {
    let (major, minor, patch, build) = parse_version_tuple(version);
    let ver_str = format!("{major}.{minor}.{patch}.{build}");

    let ver_ms = ((major as u32) << 16) | (minor as u32);
    let ver_ls = ((patch as u32) << 16) | (build as u32);
    let fixed_info: [u32; 13] = [
        0xFEEF_04BD, // dwSignature
        0x0001_0000, // dwStrucVersion
        ver_ms,      // dwFileVersionMS
        ver_ls,      // dwFileVersionLS
        ver_ms,      // dwProductVersionMS
        ver_ls,      // dwProductVersionLS
        0x0000_003F, // dwFileFlagsMask
        0x0000_0000, // dwFileFlags
        0x0004_0004, // dwFileOS (VOS_NT_WINDOWS32)
        0x0000_0001, // dwFileType (VFT_APP)
        0x0000_0000, // dwFileSubtype
        0x0000_0000, // dwFileDateMS
        0x0000_0000, // dwFileDateLS
    ];
    let mut fixed_bytes = Vec::with_capacity(52);
    for word in fixed_info {
        fixed_bytes.extend_from_slice(&word.to_le_bytes());
    }

    let strings = vec![
        build_string_entry("CompanyName", "TwopDock"),
        build_string_entry("FileDescription", "TwopDock"),
        build_string_entry("FileVersion", &ver_str),
        build_string_entry("InternalName", "TwopDock"),
        build_string_entry("LegalCopyright", "Copyright (c) 2026 Felix Ray"),
        build_string_entry("OriginalFilename", "TwopDock.exe"),
        build_string_entry("ProductName", "TwopDock"),
        build_string_entry("ProductVersion", &ver_str),
    ];
    let string_table = build_version_block("040904B0", 1, 0, &[], &strings);
    let string_file_info = build_version_block("StringFileInfo", 1, 0, &[], &[string_table]);

    let translation_bytes: [u8; 4] = [0x09, 0x04, 0xB0, 0x04];
    let var_entry = build_version_block("Translation", 0, 4, &translation_bytes, &[]);
    let var_file_info = build_version_block("VarFileInfo", 1, 0, &[], &[var_entry]);

    build_version_block(
        "VS_VERSION_INFO",
        0,
        fixed_bytes.len() as u16,
        &fixed_bytes,
        &[string_file_info, var_file_info],
    )
}

fn build_res_from_ico(ico: &[u8], version: &str) -> Result<Vec<u8>, String> {
    if ico.len() < 6 {
        return Err("icon.ico too small".into());
    }
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let ico_type = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    if reserved != 0 || ico_type != 1 || count == 0 {
        return Err("invalid ICO header".into());
    }
    let table_end = 6 + (count as usize) * 16;
    if ico.len() < table_end {
        return Err("truncated ICO directory".into());
    }

    let mut res = Vec::new();
    // Standard 32-byte empty .res header
    res.extend_from_slice(&0u32.to_le_bytes());
    res.extend_from_slice(&32u32.to_le_bytes());
    res.extend_from_slice(&[0xFF, 0xFF, 0x00, 0x00, 0xFF, 0xFF, 0x00, 0x00]);
    res.extend_from_slice(&[0u8; 16]);

    let mut grp = Vec::with_capacity(6 + (count as usize) * 14);
    grp.extend_from_slice(&0u16.to_le_bytes());
    grp.extend_from_slice(&1u16.to_le_bytes());
    grp.extend_from_slice(&count.to_le_bytes());

    for i in 0..(count as usize) {
        let e = &ico[6 + i * 16..6 + (i + 1) * 16];
        let bytes_in_res = u32::from_le_bytes([e[8], e[9], e[10], e[11]]) as usize;
        let img_offset = u32::from_le_bytes([e[12], e[13], e[14], e[15]]) as usize;
        let img_end = img_offset
            .checked_add(bytes_in_res)
            .ok_or_else(|| "ICO entry overflow".to_string())?;
        if img_end > ico.len() {
            return Err("truncated ICO payload".into());
        }

        let icon_id = (i + 1) as u16;
        push_res_record(&mut res, 3, icon_id, 0x1010, 0, &ico[img_offset..img_end]);

        let planes = u16::from_le_bytes([e[4], e[5]]);
        let bit_count = u16::from_le_bytes([e[6], e[7]]);
        grp.extend_from_slice(&e[0..4]);
        grp.extend_from_slice(&(if planes == 0 { 1 } else { planes }).to_le_bytes());
        grp.extend_from_slice(&(if bit_count == 0 { 32 } else { bit_count }).to_le_bytes());
        grp.extend_from_slice(&(bytes_in_res as u32).to_le_bytes());
        grp.extend_from_slice(&icon_id.to_le_bytes());
    }

    push_res_record(&mut res, 14, 1, 0x1030, 0, &grp);

    let version_info = build_version_info_bytes(version);
    push_res_record(&mut res, 16, 1, 0x0030, 0x0409, &version_info);
    Ok(res)
}

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=Cargo.toml");
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }

    let version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".to_string());
    let ico = fs::read("assets/icon.ico").expect("failed to read assets/icon.ico");
    let res = build_res_from_ico(&ico, &version)
        .expect("failed to build Win32 .res from assets/icon.ico");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let res_path = out_dir.join("app.res");
    fs::write(&res_path, res).expect("failed to write app.res");
    println!("cargo:rustc-link-arg-bins={}", res_path.display());
}
