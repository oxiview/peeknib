use super::*;

const SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 4 2">
    <rect width="2" height="2" fill="red" opacity="0.5"/>
</svg>"#;

#[test]
fn sources_can_be_shared_by_render_workers() {
    fn assert_shared<T: Send + Sync>() {}
    assert_shared::<Media>();
}

#[test]
fn zoomed_svg_produces_straight_alpha_pixels() {
    let svg = from_bytes(SVG, "SVG").unwrap();
    assert_eq!(svg.pages(), 1);
    assert_eq!(svg.size(0), (4., 2.));
    let pixels = svg.render(0, 2.).unwrap();
    assert_eq!((pixels.width, pixels.height), (8, 4));
    assert_eq!(&pixels.rgba[..3], &[255, 0, 0]);
    assert!((127..=128).contains(&pixels.rgba[3]));
    assert_eq!(pixels.rgba[7 * 4 + 3], 0);
}

#[test]
fn bitmap_decoding_detects_signatures_and_preserves_dimensions() {
    let image =
        DynamicImage::ImageRgb8(image::RgbImage::from_pixel(3, 5, image::Rgb([230, 10, 40])));
    for format in [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::WebP] {
        let mut bytes = Cursor::new(vec![]);
        image.write_to(&mut bytes, format).unwrap();
        let media = from_bytes(bytes.get_ref(), "").unwrap();
        assert_eq!(media.size(0), (3., 5.));
        let output = media.render(0, 2.).unwrap();
        assert_eq!(output.rgba.len(), 6 * 10 * 4);
        assert!(output.rgba[0] > 200);
        assert_eq!(output.rgba[3], 255);
    }
}

#[test]
fn transparent_bitmap_edges_keep_the_visible_color() {
    let image = RgbaImage::from_raw(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 0]).unwrap();
    let output = resize(&image, 1, 1).unwrap();
    assert_eq!(&output[..3], &[255, 0, 0]);
    assert!((127..=128).contains(&output[3]));
    assert_eq!(resize(&image, 2, 1).unwrap(), image.into_raw());
}

#[test]
fn invalid_input_and_excessive_allocations_are_rejected() {
    assert!(from_bytes(b"garbage", "webp").is_err());
    assert!(from_bytes(b"<svg", "svg").is_err());
    let svg = from_bytes(SVG, "").unwrap();
    assert_eq!(svg.size(1), (0., 0.));
    assert!(svg.render(1, 1.).is_err());
    for scale in [0., -1., f32::NAN, f32::INFINITY, 2_000., f32::MAX] {
        assert!(svg.render(0, scale).is_err());
    }
}

#[cfg(target_os = "macos")]
#[test]
fn pdf_respects_page_rotation_coordinate_system_and_zoom() {
    use std::fmt::Write;
    let commands = "1 0 0 rg 0 6 24 6 re f";
    let mut source = String::from("%PDF-1.4\n");
    let mut xref = String::from("xref\n0 6\n0000000000 65535 f \n");
    for (i, body) in [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 24 12] >>",
        "<< /Type /Page /Parent 2 0 R /Resources << >> /Contents 5 0 R >>",
        "<< /Type /Page /Parent 2 0 R /Resources << >> /Contents 5 0 R /Rotate 90 >>",
        &format!(
            "<< /Length {} >>\nstream\n{commands}\nendstream",
            commands.len()
        ),
    ]
    .iter()
    .enumerate()
    {
        writeln!(xref, "{:010} 00000 n ", source.len()).unwrap();
        writeln!(source, "{} 0 obj\n{body}\nendobj", i + 1).unwrap();
    }
    let start = source.len();
    writeln!(
        source,
        "{xref}trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{start}\n%%EOF"
    )
    .unwrap();
    let pdf = from_bytes(source.as_bytes(), "pdf").unwrap();
    assert_eq!(pdf.pages(), 2);
    assert_eq!(pdf.size(0), (24., 12.));
    assert_eq!(pdf.size(1), (12., 24.));
    assert!(pdf.render(2, 1.).is_err());
    let page = pdf.render(0, 1.).unwrap();
    assert_eq!(&page.rgba[..4], &[255, 0, 0, 255]);
    assert_eq!(&page.rgba[page.rgba.len() - 4..], &[255; 4]);
    let rotated = pdf.render(1, 2.).unwrap();
    assert_eq!((rotated.width, rotated.height), (24, 48));
    assert_eq!(&rotated.rgba[..4], &[255; 4]);
    assert_eq!(&rotated.rgba[rotated.rgba.len() - 4..], &[255, 0, 0, 255]);
}
