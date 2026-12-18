use resvg::{tiny_skia, usvg};
use std::{env, fs, path::PathBuf};
fn main() {
    println!("cargo:rerun-if-changed=assets/logo.svg");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let tree = usvg::Tree::from_data(include_bytes!("assets/logo.svg"), &usvg::Options::default())
        .unwrap();
    let sizes = [16u32, 20, 24, 32, 40, 48, 64, 128, 256];
    let mut ico = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut images = Vec::new();
    for size in sizes {
        let mut pix = tiny_skia::Pixmap::new(size, size).unwrap();
        let scale = size as f32 / 256.;
        resvg::render(
            &tree,
            tiny_skia::Transform::from_scale(scale, scale),
            &mut pix.as_mut(),
        );
        let png = pix.encode_png().unwrap();
        if size == 256 {
            fs::write(out.join("logo.png"), &png).unwrap();
        }
        ico.extend([size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
        ico.extend((png.len() as u32).to_le_bytes());
        ico.extend(((6 + 16 * sizes.len() + images.len()) as u32).to_le_bytes());
        images.extend(png);
    }
    ico.extend(images);
    let path = out.join("qingluping.ico");
    fs::write(&path, ico).unwrap();
    winresource::WindowsResource::new()
        .set_icon(path.to_str().unwrap())
        .set("ProductName", "轻录屏")
        .set("FileDescription", "轻录屏")
        .compile()
        .unwrap();
}
