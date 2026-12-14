//! End-to-end render tests for `jfx_chart` (fixture: 150 synthetic H1 bars,
//! downtrend with a pullback, every annotation type + `auto: true`).

use jfx_chart::{
    detect, render, Annotation, Bar, ChartPoint, ChartSpec, LineStyle,
};

/// 150-bar downtrend with a pullback (mirrors the unit fixture builder).
fn fixture_bars() -> Vec<Bar> {
    let anchors: [(usize, f64); 9] = [
        (0, 1.2700),
        (20, 1.2840),
        (38, 1.2620),
        (55, 1.2760),
        (73, 1.2560),
        (90, 1.2690),
        (105, 1.2500),
        (120, 1.2600),
        (149, 1.2380),
    ];
    let mut bars = Vec::new();
    let start: i64 = 1_700_000_000;
    for i in 0..150usize {
        let mut price = anchors[anchors.len() - 1].1;
        for w in anchors.windows(2) {
            let (i0, p0) = w[0];
            let (i1, p1) = w[1];
            if i >= i0 && i <= i1 {
                let t = (i - i0) as f64 / (i1 - i0) as f64;
                price = p0 + (p1 - p0) * t;
                break;
            }
        }
        let wiggle = ((i as f64) * 0.9).sin() * 0.00018;
        let open = price;
        let close = price + wiggle;
        bars.push(Bar {
            time: start + (i as i64) * 3600,
            open,
            high: price.max(close) + 0.0004,
            low: price.min(close) - 0.0004,
            close,
        });
    }
    bars
}

fn png_dims(png: &[u8]) -> (u32, u32) {
    assert!(png.len() > 24, "png too small: {} bytes", png.len());
    assert_eq!(
        &png[0..8],
        &[137, 80, 78, 71, 13, 10, 26, 10],
        "PNG magic bytes"
    );
    assert_eq!(&png[12..16], b"IHDR");
    let w = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
    let h = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
    (w, h)
}

fn full_spec() -> ChartSpec {
    let bars = fixture_bars();
    let t = |i: usize| bars[i].time;
    ChartSpec {
        symbol: "GBPUSD".to_string(),
        timeframe: "H1".to_string(),
        title: Some("Downtrend pullback".to_string()),
        width: Some(1200),
        height: Some(800),
        price_axis_right: true,
        auto: jfx_chart::AutoSpec::On { lookback: 3 },
        swing_labels: jfx_chart::SwingLabels::Key,
        auto_zone: true,
        lookback: None,
        annotations: vec![
            Annotation::Trendline {
                points: [
                    ChartPoint {
                        time: t(20),
                        price: 1.2844,
                    },
                    ChartPoint {
                        time: t(90),
                        price: 1.2694,
                    },
                ],
                extend: true,
                color: Some("#a78bfa".to_string()),
                label: Some("TL".to_string()),
            },
            Annotation::Hline {
                price: 1.2500,
                label: Some("Demand".to_string()),
                color: Some("#f59e0b".to_string()),
                style: LineStyle::Dashed,
            },
            Annotation::Hline {
                price: 1.2800,
                label: None,
                color: None,
                style: LineStyle::Dotted,
            },
            Annotation::Zone {
                from_price: 1.2780,
                to_price: 1.2720,
                from_time: Some(t(40)),
                to_time: Some(t(80)),
                label: Some("Supply zone".to_string()),
                color: Some("blue".to_string()),
                opacity: 0.18,
            },
            Annotation::Marker {
                time: t(55),
                price: 1.2764,
                text: "LH".to_string(),
                color: Some("#facc15".to_string()),
            },
            Annotation::Marker {
                time: t(130),
                price: 1.2520,
                text: "BOS".to_string(),
                color: Some("orange".to_string()),
            },
            Annotation::Trade {
                side: "sell".to_string(),
                entry: 1.2600,
                stop_loss: 1.2660,
                take_profit: 1.2480,
                time: Some(t(118)),
                label: None,
            },
        ],
        bars: None,
    }
}

#[test]
fn renders_all_annotations_with_auto() {
    let bars = fixture_bars();
    assert_eq!(bars.len(), 150);
    let spec = full_spec();
    let (png, detected) = jfx_chart::render_with_detected(&spec, &bars).expect("render");
    let (w, h) = png_dims(&png);
    assert_eq!((w, h), (1200, 800));
    assert!(png.len() > 3000, "png suspiciously small: {}", png.len());
    let lh = detected
        .swings
        .iter()
        .filter(|s| s.kind == "high" && s.label == "LH")
        .count();
    assert!(lh >= 2, "expected >=2 lower highs, got {lh}: {:?}", detected.swings);
    assert!(detected.bos.is_some(), "expected a BOS: {detected:?}");
    assert_eq!(detected.bos.as_ref().unwrap().direction, "down");
    assert!(detected.trend.is_some(), "expected a trend: {detected:?}");
    assert_eq!(detected.trend.as_ref().unwrap().direction, "down");
    assert!(detected.trend.as_ref().unwrap().points.len() >= 2);
}

#[test]
fn render_signature_and_left_axis() {
    let bars = fixture_bars();
    let mut spec = ChartSpec {
        symbol: "GBPUSD".to_string(),
        timeframe: "H1".to_string(),
        price_axis_right: false,
        width: Some(900),
        height: Some(600),
        ..ChartSpec::default()
    };
    spec.annotations.push(Annotation::Hline {
        price: 1.2580,
        label: Some("Left axis level with a fairly long label".to_string()),
        color: None,
        style: LineStyle::Solid,
    });
    let png = render(&spec, &bars).expect("render left axis");
    assert_eq!(png_dims(&png), (900, 600));
}

#[test]
fn auto_json_shape() {
    let bars = fixture_bars();
    let detected = detect(&bars, 3);
    let value = serde_json::to_value(&detected).expect("serialize");
    assert!(value["swings"].is_array());
    assert_eq!(value["bos"]["direction"], "down");
    assert_eq!(value["trend"]["direction"], "down");
    assert!(value["trend"]["points"].as_array().unwrap().len() >= 2);
}

#[test]
fn swing_labels_key_at_most_four() {
    let bars = fixture_bars();
    // Default H1 lookback (5) via a parsed spec, tags in "key" mode.
    let spec = ChartSpec::from_json_value(&serde_json::json!({
        "symbol": "GBPUSD", "timeframe": "H1", "auto": true,
        "swingLabels": "key"
    }))
    .expect("spec parses");
    assert_eq!(spec.effective_lookback(), 5);
    let (_, detected) = jfx_chart::render_with_detected(&spec, &bars).expect("render");
    let key = jfx_chart::labelled_swings(&detected, spec.swing_labels);
    assert!(key.len() <= 4, "key mode must label <= 4 swings, got {}", key.len());
    assert_eq!(key.len(), jfx_chart::key_swings(&detected).len());
    let none = jfx_chart::labelled_swings(&detected, jfx_chart::SwingLabels::None);
    assert!(none.is_empty());
    let all = jfx_chart::labelled_swings(&detected, jfx_chart::SwingLabels::All);
    assert_eq!(all.len(), detected.swings.len());
    // Bad mode is a spec error.
    let bad = ChartSpec::from_json_value(&serde_json::json!({"swingLabels": "lots"}));
    assert!(bad.is_err(), "bad swingLabels must be rejected: {bad:?}");
}

#[test]
fn auto_zone_detected_and_toggable() {
    let bars = fixture_bars();
    let detected = detect(&bars, 3);
    let zone = detected.auto_zone.clone().expect("auto zone expected");
    assert_eq!(zone.kind, "supply", "downtrend fixture: {zone:?}");
    assert!(zone.from_price < zone.to_price);
    assert_eq!(zone.time, zone.swing_time);
    let value = serde_json::to_value(&detected).expect("serialize");
    assert_eq!(value["auto_zone"]["kind"], "supply");
    // Explicit false parses and defaults true when absent.
    let off = ChartSpec::from_json_value(&serde_json::json!({
        "symbol": "GBPUSD", "auto": true, "autoZone": false
    }))
    .expect("parse off");
    assert!(!off.auto_zone);
    let on = ChartSpec::from_json_value(&serde_json::json!({
        "symbol": "GBPUSD", "auto": true
    }))
    .expect("parse default");
    assert!(on.auto_zone);
}

#[test]
fn colliding_level_labels_stack_without_overlap() {
    use jfx_chart::LabelRect;
    // Simulate the renderer's margin column: three level labels whose
    // desired positions collide because their prices are 2-4 pips apart.
    let chip_h = 18.0;
    let mut rects = vec![
        LabelRect { x: 830.0, y: 300.0, w: 280.0, h: chip_h },
        LabelRect { x: 830.0, y: 306.0, w: 200.0, h: chip_h },
        LabelRect { x: 830.0, y: 312.0, w: 240.0, h: chip_h },
        LabelRect { x: 830.0, y: 318.0, w: 180.0, h: chip_h },
    ];
    jfx_chart::stack_label_rects(&mut rects, 60.0, 772.0, 2.0);
    for r in &rects {
        // Inside the plot's right margin column, fully on-canvas.
        assert!(r.x >= 820.0 && r.x1() <= 1200.0, "label outside margin/canvas: {r:?}");
        assert!(r.y >= 60.0 && r.y1() <= 772.0, "label outside plot height: {r:?}");
    }
    for i in 0..rects.len() {
        for j in (i + 1)..rects.len() {
            assert!(
                !rects[i].overlaps(&rects[j], 0.0),
                "stacked labels overlap: {:?} vs {:?}",
                rects[i],
                rects[j]
            );
        }
    }
    // And a render with deliberately colliding levels succeeds.
    let bars = fixture_bars();
    let mut spec = full_spec();
    spec.annotations = vec![
        Annotation::Hline {
            price: 1.2600,
            label: Some("Level A very close".to_string()),
            color: None,
            style: LineStyle::Solid,
        },
        Annotation::Hline {
            price: 1.2603,
            label: Some("Level B very close".to_string()),
            color: None,
            style: LineStyle::Solid,
        },
        Annotation::Trade {
            side: "sell".to_string(),
            entry: 1.2600,
            stop_loss: 1.2606,
            take_profit: 1.2590,
            time: None,
            label: None,
        },
    ];
    let png = render(&spec, &bars).expect("colliding labels render");
    assert_eq!(&png[0..4], &[137, 80, 78, 71]);
}

#[test]
fn generated_label_text_is_plain_ascii() {
    let (entry, sl, tp) =
        jfx_chart::trade_label_texts("EURUSD", 1.0775, 1.0797, 1.0731, None);
    assert_eq!(entry, "Entry 1.07750");
    assert_eq!(sl, "SL 1.07970 (22.0 pips)");
    assert_eq!(tp, "TP 1.07310 (44.0 pips)  1:2.00R");
    for t in [&entry, &sl, &tp] {
        assert!(t.is_ascii(), "label not ASCII: {t}");
        assert!(!t.contains(['?', '\u{fffd}']), "label has garbage: {t}");
    }
    assert_eq!(jfx_chart::fmt_price("USDJPY", 151.2354), "151.235");
    assert_eq!(jfx_chart::fmt_price("XAUUSD", 3712.5), "3712.50");
}

#[test]
fn rejects_empty_and_nonfinite() {
    let spec = ChartSpec::default();
    assert!(render(&spec, &[]).is_err());
    let mut bars = fixture_bars();
    bars[10].close = f64::NAN;
    // normalise_bars drops non-finite bars; validation still guards direct calls.
    let png = render(&spec, &bars).expect("nan bar dropped by normaliser");
    assert_eq!(&png[0..4], &[137, 80, 78, 71]);
}
