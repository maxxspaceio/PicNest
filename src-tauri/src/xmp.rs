//! XMP sidecar：写 `<原文件>.xmp`，含标签 / 评分 / 描述。
//! 只写 sidecar，不改原文件。

use crate::db::{Asset, Tag};
use std::io::Write;
use std::path::PathBuf;

fn xml_escape(s: &str) -> String {
    // 先剔除 XML 1.0 非法控制字符
    let cleaned: String = s.chars().filter(|c| !c.is_control() || matches!(c, '\t' | '\n' | '\r')).collect();
    cleaned.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// 生成 XMP sidecar 文本。
pub fn render_xmp(asset: &Asset, tags: &[Tag], description: &str) -> String {
    let subjects: String = tags
        .iter()
        .map(|t| format!("      <rdf:li>{}</rdf:li>\n", xml_escape(&t.name)))
        .collect();
    let ai_tags = xml_escape(&asset.ai_tags.join(", "));
    let taken = asset
        .taken_at
        .clone()
        .unwrap_or_else(|| asset.created_at.clone());
    format!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\" x:xmptk=\"PicNest\">\n \
<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n  \
<rdf:Description rdf:about=\"\"\n    \
xmlns:dc=\"http://purl.org/dc/elements/1.1/\"\n    \
xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\"\n    \
xmlns:photoshop=\"http://ns.adobe.com/photoshop/1.0/\"\n    \
xmlns:picnest=\"http://picnest.app/ns/1.0/\"\n    \
xmp:Rating=\"{rating}\"\n    \
photoshop:Headline=\"{headline}\"\n    \
picnest:aiTags=\"{ai_tags}\">\n   \
<dc:subject>\n    <rdf:Bag>\n{subjects}    </rdf:Bag>\n   </dc:subject>\n   \
<dc:description>\n    <rdf:Alt>\n     \
<rdf:li xml:lang=\"x-default\">{description}</rdf:li>\n    \
</rdf:Alt>\n   </dc:description>\n   \
<xmp:CreateDate>{taken}</xmp:CreateDate>\n  \
</rdf:Description>\n </rdf:RDF>\n</x:xmpmeta>\n<?xpacket end=\"w\"?>\n",
        rating = asset.rating,
        headline = xml_escape(&asset.filename),
        ai_tags = ai_tags,
        subjects = subjects,
        description = xml_escape(description),
        taken = xml_escape(&taken),
    )
}

/// 写 sidecar 文件 `<原文件>.xmp`，返回 sidecar 路径。
pub fn write_sidecar(asset: &Asset, tags: &[Tag], description: &str) -> std::io::Result<PathBuf> {
    if !std::path::Path::new(&asset.path).is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "原文件不存在，跳过 XMP 写回"));
    }
    let sidecar = PathBuf::from(format!("{}.xmp", asset.path));
    // 已有其他软件（如 Lightroom）写的 sidecar 不覆盖，只更新 PicNest 自己写的
    if sidecar.exists() {
        let existing = std::fs::read_to_string(&sidecar).unwrap_or_default();
        if !existing.contains("x:xmptk=\"PicNest\"") {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "已有其他软件的 XMP sidecar，未覆盖",
            ));
        }
    }
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = PathBuf::from(format!("{}.xmp.tmp-{}-{}", asset.path, std::process::id(), seq));
    {
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        file.write_all(render_xmp(asset, tags, description).as_bytes())?;
    }
    std::fs::rename(&tmp, &sidecar)?;
    Ok(sidecar)
}
