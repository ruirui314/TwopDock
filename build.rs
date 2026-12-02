use std::env;
use std::fs;
use std::path::PathBuf;

fn push_res_record(buf: &mut Vec<u8>, res_type: u16, res_id: u16, mem_flags: u16, data: &[u8]) {
    buf.extend_from_slice(&(data.len() as u32).to_le_bytes());
    buf.extend_from_slice(&32u32.to_le_bytes());
    buf.extend_from_slice(&0xFFFFu16.to_le_bytes());
    buf.extend_from_slice(&res_type.to_le_bytes());
    buf.extend_from_slice(&0xFFFFu16.to_le_bytes());
    buf.extend_from_slice(&res_id.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    buf.extend_from_slice(&mem_flags.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes()); // LanguageId (neutral)
    buf.extend_from_slice(&0u32.to_le_bytes()); // Version
    buf.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    buf.extend_from_slice(data);
    while buf.len() % 4 != 0 {
        buf.push(0);
    }
}

fn build_res_from_ico(ico: &[u8]) -> Result<Vec<u8>, String> {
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
        push_res_record(&mut res, 3, icon_id, 0x1010, &ico[img_offset..img_end]);

        let planes = u16::from_le_bytes([e[4], e[5]]);
        let bit_count = u16::from_le_bytes([e[6], e[7]]);
        grp.extend_from_slice(&e[0..4]);
        grp.extend_from_slice(&(if planes == 0 { 1 } else { planes }).to_le_bytes());
        grp.extend_from_slice(&(if bit_count == 0 { 32 } else { bit_count }).to_le_bytes());
        grp.extend_from_slice(&(bytes_in_res as u32).to_le_bytes());
        grp.extend_from_slice(&icon_id.to_le_bytes());
    }

    push_res_record(&mut res, 14, 1, 0x1030, &grp);
    Ok(res)
}

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }

    let ico = fs::read("assets/icon.ico").expect("failed to read assets/icon.ico");
    let res = build_res_from_ico(&ico).expect("failed to build Win32 .res from assets/icon.ico");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let res_path = out_dir.join("app.res");
    fs::write(&res_path, res).expect("failed to write app.res");
    println!("cargo:rustc-link-arg-bins={}", res_path.display());
}
