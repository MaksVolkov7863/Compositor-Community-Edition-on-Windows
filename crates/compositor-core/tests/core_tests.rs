use compositor_core::color::{hsl_to_rgb, rgb_to_hsl, Rgba8};
use compositor_core::document::{Document, HistoryStack};
use compositor_core::geometry::{normalize_rotation, snapped_resize, Point, Rect, Transform2D};
use compositor_core::layer::{BlendMode, Layer};
use compositor_core::units::{DocumentUnits, UnitConverter};

#[test]
fn test_geometry_rect_intersection() {
    let r1 = Rect::new(0.0, 0.0, 100.0, 100.0);
    let r2 = Rect::new(50.0, 50.0, 100.0, 100.0);
    let r3 = Rect::new(200.0, 200.0, 50.0, 50.0);

    assert!(r1.intersects(&r2));
    assert_eq!(
        r1.intersection(&r2),
        Some(Rect::new(50.0, 50.0, 50.0, 50.0))
    );
    assert!(!r1.intersects(&r3));
    assert_eq!(r1.intersection(&r3), None);
}

#[test]
fn test_transform_concat_and_inverse() {
    let t = Transform2D::translate(10.0, 20.0).concat(&Transform2D::scale(2.0, 4.0));
    let p = t.transform_point(Point::new(5.0, 3.0));
    assert_eq!(p, Point::new(20.0, 32.0));

    let inv = t.inverse().expect("invertible");
    let back = inv.transform_point(p);
    assert!((back.x - 5.0).abs() < 1e-9);
    assert!((back.y - 3.0).abs() < 1e-9);
}

#[test]
fn test_normalize_rotation_and_snapped_resize() {
    assert_eq!(normalize_rotation(3.5), 0.0);
    assert_eq!(normalize_rotation(92.0), 90.0);
    assert_eq!(normalize_rotation(271.0), -90.0);
    assert_eq!(normalize_rotation(45.0), 45.0);

    let layer = Rect::new(0.0, 0.0, 100.0, 50.0);
    let snapped = snapped_resize(layer, 800.0, 600.0, &[], Point::new(797.0, 3.0), 5.0, false);
    assert_eq!(snapped, Point::new(800.0, 0.0));
}

#[test]
fn test_unit_converter_dpi_and_formatting() {
    let conv = UnitConverter::new(300.0);
    assert_eq!(conv.to_pixels(1.0, DocumentUnits::Inches), 300.0);
    assert_eq!(conv.from_pixels(300.0, DocumentUnits::Inches), 1.0);
    assert_eq!(
        conv.parse_to_pixels("2,5", DocumentUnits::Inches),
        Some(750)
    );
    assert_eq!(conv.parse_to_pixels("12.5", DocumentUnits::Pixels), None);
    assert_eq!(conv.parse_to_pixels("50000", DocumentUnits::Pixels), None);
    assert_eq!(conv.format_pixels(300.0, DocumentUnits::Inches), "1");
    assert_eq!(conv.format_pixels(450.0, DocumentUnits::Inches), "1.5");
}

#[test]
fn test_color_conversion_roundtrip_and_hsl() {
    let c = Rgba8::new(255, 128, 64, 255);
    let f = c.to_f32();
    assert_eq!(f.to_u8(), c);
    assert_eq!(Rgba8::from_hex("#ff8040"), Some(c));
    assert_eq!(c.to_hex(), "#ff8040");

    let lin = f.srgb_to_linear().linear_to_srgb();
    assert_eq!(lin.to_u8(), c);

    let (h, s, l) = rgb_to_hsl(255, 128, 64);
    let (r, g, b) = hsl_to_rgb(h, s, l);
    assert!((r as i16 - 255).abs() <= 1);
    assert!((g as i16 - 128).abs() <= 1);
    assert!((b as i16 - 64).abs() <= 1);
}

#[test]
fn test_layer_and_document_history() {
    let mut doc = Document::new(800, 600, 72.0);
    let layer = Layer::new_raster("Background", Rect::new(0.0, 0.0, 800.0, 600.0), 800, 600);
    let id = doc.add_layer(layer);
    assert_eq!(doc.active_layer().unwrap().id, id);
    assert_eq!(BlendMode::from_name("Color Dodge"), BlendMode::ColorDodge);

    let mut history = HistoryStack::new("Init", doc.clone(), 50);
    doc.add_layer(Layer::new_raster(
        "Layer 2",
        Rect::new(0.0, 0.0, 800.0, 600.0),
        800,
        600,
    ));
    history.push("Add Layer 2", doc.clone());
    assert_eq!(history.current().layers.len(), 2);
    assert_eq!(history.undo().unwrap().layers.len(), 1);
    assert_eq!(history.redo().unwrap().layers.len(), 2);
}
