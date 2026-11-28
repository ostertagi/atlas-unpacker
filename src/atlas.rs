//! Atlas JSON parsing and sprite extraction (no UI code, unit-tested).

use image::{imageops, RgbaImage};
use serde_json::Value;
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub name: String,
    /// Rectangle in the atlas. For `rotated` frames, w/h are the *unrotated* sprite size.
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub rotated: bool,
    /// Original (untrimmed) size and the offset of the trimmed sprite inside it.
    pub src_w: u32,
    pub src_h: u32,
    pub off_x: u32,
    pub off_y: u32,
}

impl Frame {
    /// Size of the region this frame occupies inside the atlas image.
    pub fn region(&self) -> (u32, u32) {
        if self.rotated { (self.h, self.w) } else { (self.w, self.h) }
    }
}

fn num(v: &Value) -> Option<u32> {
    v.as_f64().filter(|n| *n >= 0.0).map(|n| n.round() as u32)
}

fn field(o: &Value, keys: &[&str]) -> Option<u32> {
    keys.iter().find_map(|k| o.get(*k).and_then(num))
}

fn to_frame(o: &Value, key: &str) -> Option<Frame> {
    let r = o.get("frame").unwrap_or(o);
    let (x, y) = (field(r, &["x"])?, field(r, &["y"])?);
    let (w, h) = (field(r, &["w", "width"])?, field(r, &["h", "height"])?);
    let name = o
        .get("filename")
        .or_else(|| o.get("name"))
        .and_then(Value::as_str)
        .unwrap_or(key)
        .to_string();
    let (mut src_w, mut src_h) = (w, h);
    if let Some(s) = o.get("sourceSize") {
        if let (Some(a), Some(b)) = (field(s, &["w"]), field(s, &["h"])) {
            src_w = a;
            src_h = b;
        }
    }
    let (mut off_x, mut off_y) = (0, 0);
    if let Some(s) = o.get("spriteSourceSize") {
        off_x = field(s, &["x"]).unwrap_or(0);
        off_y = field(s, &["y"]).unwrap_or(0);
    }
    let rotated = o.get("rotated").and_then(Value::as_bool).unwrap_or(false);
    Some(Frame { name, x, y, w, h, rotated, src_w, src_h, off_x, off_y })
}

fn collect(v: &Value) -> Vec<Frame> {
    match v {
        Value::Array(a) => a
            .iter()
            .enumerate()
            .filter_map(|(i, o)| to_frame(o, &format!("sprite_{i}")))
            .collect(),
        Value::Object(m) => m.iter().filter_map(|(k, o)| to_frame(o, k)).collect(),
        _ => vec![],
    }
}

/// Supports TexturePacker / Phaser / Pixi / Aseprite (hash or array), Phaser multi-atlas,
/// and plain `name/x/y/w/h` lists or maps.
pub fn parse(json: &Value, image_name: &str) -> Result<Vec<Frame>, String> {
    let src = if let Some(t) = json.get("textures").and_then(Value::as_array) {
        t.iter()
            .find(|t| t.get("image").and_then(Value::as_str) == Some(image_name))
            .or_else(|| t.first())
            .and_then(|t| t.get("frames"))
    } else {
        json.get("frames").or_else(|| json.get("sprites"))
    };
    let frames = collect(src.unwrap_or(json));
    if frames.is_empty() {
        Err("No sprite rectangles found in this JSON.".into())
    } else {
        Ok(frames)
    }
}

/// Cuts one sprite out of the atlas. Returns `None` if the rectangle is outside the image.
pub fn crop(atlas: &RgbaImage, f: &Frame, restore: bool) -> Option<RgbaImage> {
    let (rw, rh) = f.region();
    if rw == 0 || rh == 0 || f.x.checked_add(rw)? > atlas.width() || f.y.checked_add(rh)? > atlas.height() {
        return None;
    }
    let mut s = imageops::crop_imm(atlas, f.x, f.y, rw, rh).to_image();
    if f.rotated {
        s = imageops::rotate270(&s); // packers store rotated sprites 90° clockwise
    }
    if restore && (f.src_w != f.w || f.src_h != f.h) {
        let mut c = RgbaImage::new(f.src_w, f.src_h);
        imageops::overlay(&mut c, &s, f.off_x as i64, f.off_y as i64);
        return Some(c);
    }
    Some(s)
}

/// Safe, unique `.png` output names (keeps sub-folders, drops `..`).
pub fn clean_names(frames: &[Frame]) -> Vec<String> {
    let mut used = HashSet::new();
    frames
        .iter()
        .map(|f| {
            let parts: Vec<String> = f
                .name
                .replace('\\', "/")
                .split('/')
                .filter(|s| !s.is_empty() && *s != "." && *s != "..")
                .map(|s| s.chars().map(|c| if ":*?\"<>|".contains(c) { '_' } else { c }).collect())
                .collect();
            let mut n = parts.join("/");
            if n.is_empty() {
                n = "sprite".into();
            }
            let lower = n.to_lowercase();
            for ext in [".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp"] {
                if lower.ends_with(ext) {
                    n.truncate(n.len() - ext.len());
                    break;
                }
            }
            let mut cand = format!("{n}.png");
            let mut i = 1;
            while !used.insert(cand.to_lowercase()) {
                cand = format!("{n}_{i}.png");
                i += 1;
            }
            cand
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn rotated_sprite_is_restored() {
        let mut sprite = RgbaImage::new(2, 3);
        for (i, p) in sprite.pixels_mut().enumerate() {
            *p = Rgba([i as u8 * 10, 0, 0, 255]);
        }
        let packed = imageops::rotate90(&sprite); // what a packer writes: 3x2 region
        let mut atlas = RgbaImage::new(8, 8);
        imageops::overlay(&mut atlas, &packed, 4, 5);
        let f = Frame { name: "a".into(), x: 4, y: 5, w: 2, h: 3, rotated: true, src_w: 2, src_h: 3, off_x: 0, off_y: 0 };
        assert_eq!(crop(&atlas, &f, false).unwrap(), sprite);
    }

    #[test]
    fn parses_hash_array_and_multiatlas() {
        let hash: Value = serde_json::from_str(r#"{"frames":{"a.png":{"frame":{"x":1,"y":2,"w":3,"h":4},"rotated":false,"spriteSourceSize":{"x":1,"y":1,"w":3,"h":4},"sourceSize":{"w":5,"h":6}}}}"#).unwrap();
        let f = parse(&hash, "x.png").unwrap();
        assert_eq!((f[0].x, f[0].src_w, f[0].off_x), (1, 5, 1));
        let arr: Value = serde_json::from_str(r#"{"frames":[{"filename":"b","frame":{"x":0,"y":0,"w":2,"h":2}}]}"#).unwrap();
        assert_eq!(parse(&arr, "x.png").unwrap()[0].name, "b");
        let multi: Value = serde_json::from_str(r#"{"textures":[{"image":"x.png","frames":[{"filename":"c","frame":{"x":0,"y":0,"w":1,"h":1}}]}]}"#).unwrap();
        assert_eq!(parse(&multi, "x.png").unwrap().len(), 1);
    }

    #[test]
    fn names_are_unique_and_safe() {
        let mk = |n: &str| Frame { name: n.into(), x: 0, y: 0, w: 1, h: 1, rotated: false, src_w: 1, src_h: 1, off_x: 0, off_y: 0 };
        let n = clean_names(&[mk("../a.png"), mk("a"), mk("b/c:d")]);
        assert_eq!(n, vec!["a.png", "a_1.png", "b/c_d.png"]);
    }
}
