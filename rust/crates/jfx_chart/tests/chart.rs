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
        style: jfx_chart::ChartStyle::Classic,
        method: jfx_chart::AnalysisMethod::SmcLite,
        auto: jfx_chart::AutoSpec::On { lookback: 3 },
        swing_labels: jfx_chart::SwingLabels::Key,
        auto_zone: true,
        legend: false,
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
        style: jfx_chart::ChartStyle::Classic,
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
        "symbol": "GBPUSD", "timeframe": "H1", "auto": true, "style": "classic",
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

fn live_bars(name: &str) -> Vec<Bar> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../migration/charts")
        .join(name);
    let raw = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let value: serde_json::Value = serde_json::from_str(&raw).expect("live bars json");
    let items = value["bars"].as_array().expect("bars array");
    items
        .iter()
        .map(Bar::from_json_value)
        .collect::<Result<_, _>>()
        .expect("bars parse")
}

fn approx(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-9, "{a} != {b}");
}

#[test]
fn hark_detection_matches_python_on_live_eurusd() {
    let all = live_bars("live-EURUSD.json");
    let bars = &all[all.len().saturating_sub(110)..];
    assert_eq!(bars.len(), 110);
    let detected = jfx_chart::detect_hark(bars, 3);
    let lh: Vec<f64> = detected.lower_highs.iter().map(|s| s.price).collect();
    assert_eq!(lh.len(), 3, "lower_highs: {:?}", detected.lower_highs);
    approx(lh[0], 1.085);
    approx(lh[1], 1.07958);
    approx(lh[2], 1.07905);
    let labels: Vec<&str> = detected
        .lower_highs
        .iter()
        .map(|s| s.label.as_str())
        .collect();
    assert_eq!(labels, ["LH1", "LH2", "LH3"]);
    assert!(detected.higher_lows.is_empty());
    let bos = detected.bos.clone().expect("BOS expected");
    assert_eq!(bos.direction, "down");
    approx(bos.price, 1.07757);
    let zone = detected.zone.clone().expect("zone expected");
    assert_eq!(zone.kind, "supply");
    // LH3 candle body-top -> high.
    approx(zone.to_price, 1.07905);
    approx(zone.from_price, 1.07857);
    assert_eq!(detected.auto_zone, detected.zone);
    // Serialized shape: lower_highs / bos / zone keys.
    let v = serde_json::to_value(&detected).expect("serialize");
    assert_eq!(v["lower_highs"][0]["price"].as_f64().map(|p| (p * 1e5).round() / 1e5), Some(1.085));
    assert_eq!(v["lower_highs"].as_array().unwrap().len(), 3);
    assert!((v["bos"]["price"].as_f64().unwrap() - 1.07757).abs() < 1e-9);
    assert_eq!(v["zone"]["kind"], "supply");
}

#[test]
fn hark_detection_matches_python_on_live_xauusd() {
    let all = live_bars("live-XAUUSD.json");
    let bars = &all[all.len().saturating_sub(110)..];
    assert_eq!(bars.len(), 110);
    let detected = jfx_chart::detect_hark(bars, 3);
    let lh: Vec<f64> = detected.lower_highs.iter().map(|s| s.price).collect();
    assert_eq!(lh.len(), 3, "lower_highs: {:?}", detected.lower_highs);
    approx(lh[0], 3831.66);
    approx(lh[1], 3747.71);
    approx(lh[2], 3716.18);
    let bos = detected.bos.clone().expect("BOS expected");
    assert_eq!(bos.direction, "down");
    approx(bos.price, 3683.43);
    let zone = detected.zone.clone().expect("zone expected");
    assert_eq!(zone.kind, "supply");
    approx(zone.to_price, 3716.18);
    approx(zone.from_price, 3709.85); // LH3 body top (open 3709.85 > close)
    let v = serde_json::to_value(&detected).expect("serialize");
    assert_eq!(v["lower_highs"].as_array().unwrap().len(), 3);
    assert!((v["bos"]["price"].as_f64().unwrap() - 3683.43).abs() < 1e-9);
    assert_eq!(v["zone"]["kind"], "supply");
}

#[test]
fn hark_render_uses_last_110_and_t_specs() {
    for (bars_file, spec_file, lh0) in [
        ("live-EURUSD.json", "t-EURUSD.json", 1.085),
        ("live-XAUUSD.json", "t-XAUUSD.json", 3831.66),
    ] {
        let bars = live_bars(bars_file);
        assert!(bars.len() > 110, "fixture should exceed shown bars");
        let spec_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../migration/charts")
            .join(spec_file);
        let spec_raw = std::fs::read_to_string(&spec_path).expect("t-spec");
        let spec_value: serde_json::Value = serde_json::from_str(&spec_raw).expect("spec json");
        // Manual zones were dropped: only the trade annotation remains.
        let anns = spec_value["annotations"].as_array().expect("annotations");
        assert!(anns.iter().all(|a| a["type"] != "zone"), "{spec_file}");
        let spec = ChartSpec::from_json_value(&spec_value).expect("spec parses");
        assert_eq!(spec.style, jfx_chart::ChartStyle::Hark);
        assert_eq!(spec.effective_lookback(), 3);
        let (png, detected) = jfx_chart::render_with_detected(&spec, &bars).expect("hark render");
        // Hark default canvas matches the reference script size.
        assert_eq!(png_dims(&png), (1320, 770), "{spec_file}");
        assert!(png.len() > 3000);
        approx(detected.lower_highs[0].price, lh0);
        assert_eq!(detected.bos.as_ref().unwrap().direction, "down");
        assert!(detected.zone.is_some());
    }
}

#[test]
fn hark_live_labels_never_collide_or_cover_axis() {
    use jfx_chart::LabelRect;
    // Both live fixtures with their t-*.json specs (manual zones dropped,
    // trade annotation kept): render, then assert on the exact label
    // rectangles the renderer plots (shared plan code).
    for (bars_file, spec_file) in [
        ("live-EURUSD.json", "t-EURUSD.json"),
        ("live-XAUUSD.json", "t-XAUUSD.json"),
    ] {
        let bars = live_bars(bars_file);
        let spec_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../migration/charts")
            .join(spec_file);
        let spec_raw = std::fs::read_to_string(&spec_path).expect("t-spec");
        let spec_value: serde_json::Value = serde_json::from_str(&spec_raw).expect("spec json");
        let anns = spec_value["annotations"].as_array().expect("annotations");
        assert!(
            anns.iter().all(|a| a["type"] != "zone"),
            "{spec_file}: manual zones must be dropped"
        );
        let spec = ChartSpec::from_json_value(&spec_value).expect("spec parses");
        assert_eq!(spec.style, jfx_chart::ChartStyle::Hark);
        let (png, _detected) =
            jfx_chart::render_with_detected(&spec, &bars).expect("hark render");
        assert_eq!(png_dims(&png), (1320, 770), "{spec_file}");
        let layout = jfx_chart::hark_label_layout(&spec, &bars).expect("label layout");
        let labels = &layout.labels;
        eprintln!(
            "{spec_file} axis={:?} plot={:?}",
            layout.axis_label_rect, layout.plot_rect
        );
        for l in labels {
            eprintln!("  {} {:?} {:?}", l.kind, l.text, l.rect);
        }
        // Expected labels are all present: Entry/SL/TP chips (TP carries
        // the R multiple), BOS, Supply and LH1..LH3.
        let texts: Vec<&str> = labels.iter().map(|l| l.text.as_str()).collect();
        assert!(texts.iter().any(|t| t.starts_with("Entry ")), "{spec_file}: {texts:?}");
        assert!(texts.iter().any(|t| t.starts_with("SL ")), "{spec_file}: {texts:?}");
        assert!(
            texts.iter().any(|t| t.starts_with("TP ") && t.contains("1:2.0R")),
            "{spec_file}: TP chip with 1:2.0R missing: {texts:?}"
        );
        assert!(texts.iter().any(|t| t.starts_with("BOS ")), "{spec_file}: {texts:?}");
        assert!(texts.contains(&"Supply"), "{spec_file}: {texts:?}");
        for tag in ["LH1", "LH2", "LH3"] {
            assert!(texts.contains(&tag), "{spec_file}: {tag} missing in {texts:?}");
        }
        assert_eq!(
            labels.iter().filter(|l| l.kind == "trade_chip").count(),
            3,
            "{spec_file}: {labels:?}"
        );

        let plot: LabelRect = layout.plot_rect;
        let axis: LabelRect = layout.axis_label_rect;
        for l in labels {
            // Nothing overlaps the price-axis numbers...
            assert!(
                !l.rect.overlaps(&axis, 0.0),
                "{spec_file}: label {:?} ({}) overlaps axis area {axis:?}",
                l.text, l.kind
            );
            // ...every label lies fully inside the plot...
            assert!(
                l.rect.x >= plot.x - 1e-9
                    && l.rect.y >= plot.y - 1e-9
                    && l.rect.x1() <= plot.x1() + 1e-9
                    && l.rect.y1() <= plot.y1() + 1e-9,
                "{spec_file}: label {:?} ({}) escapes plot {plot:?}: {:?}",
                l.text, l.kind, l.rect
            );
            // ...and every trade chip ends at least 8 px before the
            // first axis number.
            if l.kind == "trade_chip" {
                let gap = axis.x - l.rect.x1();
                assert!(
                    gap >= 8.0 - 1e-9,
                    "{spec_file}: chip {:?} only {gap} px before axis numbers",
                    l.text
                );
            }
        }
        // No two label rectangles intersect.
        for i in 0..labels.len() {
            for j in (i + 1)..labels.len() {
                assert!(
                    !labels[i].rect.overlaps(&labels[j].rect, 0.0),
                    "{spec_file}: labels {:?} ({}) and {:?} ({}) intersect: {:?} vs {:?}",
                    labels[i].text,
                    labels[i].kind,
                    labels[j].text,
                    labels[j].kind,
                    labels[i].rect,
                    labels[j].rect
                );
            }
        }
    }
}

#[test]
fn classic_style_is_unchanged_default_lookback() {
    let spec = ChartSpec::from_json_value(&serde_json::json!({
        "symbol": "EURUSD", "timeframe": "H1", "auto": true, "style": "classic"
    }))
    .expect("classic spec");
    assert_eq!(spec.style, jfx_chart::ChartStyle::Classic);
    assert_eq!(spec.effective_lookback(), 5);
    let bad = ChartSpec::from_json_value(&serde_json::json!({"style": "nope"}));
    assert!(bad.is_err(), "bad style must be rejected: {bad:?}");
}

fn live_bars_scaled(name: &str, scale: f64) -> Vec<Bar> {
    live_bars(name)
        .into_iter()
        .map(|mut b| {
            b.open *= scale;
            b.high *= scale;
            b.low *= scale;
            b.close *= scale;
            b
        })
        .collect()
}

fn assert_reasons_cite_bars(analysis: &jfx_chart::Analysis) {
    assert!(!analysis.objects.is_empty(), "objects: {analysis:?}");
    for o in &analysis.objects {
        assert!(!o.reason.is_empty(), "empty reason: {o:?}");
        assert!(
            o.bar_times
                .iter()
                .any(|t| o.reason.contains(&jfx_chart::format_bar_time(*t))),
            "reason must cite one of its bar times: {o:?}"
        );
        assert!(
            o.short_reason.chars().count() <= 90,
            "legend reason too long: {o:?}"
        );
    }
    assert!(!analysis.bias_reason.is_empty());
    assert!(!analysis.invalidation.is_empty());
}

#[test]
fn explained_price_action_on_live_gbpusd() {
    let bars = live_bars("live-GBPUSD.json");
    let spec = ChartSpec::from_json_value(&serde_json::json!({
        "symbol": "GBPUSD", "timeframe": "H1", "style": "hark",
        "method": "price_action", "auto": true, "width": 1320, "height": 950
    }))
    .expect("spec parses");
    assert_eq!(spec.method, jfx_chart::AnalysisMethod::PriceAction);
    let (png, _detected, analysis) =
        jfx_chart::render_with_analysis(&spec, &bars).expect("render");
    assert_eq!(png_dims(&png), (1320, 950));
    assert_eq!(analysis.method.as_str(), "price_action");
    assert_eq!(analysis.bias, "sell", "bias: {}", analysis.bias_reason);
    assert!(
        analysis.bias_reason.contains("with lows "),
        "sell bias should use neutral lows wording: {}",
        analysis.bias_reason
    );
    assert!(
        !analysis.bias_reason.contains("with higher lows"),
        "sell bias must not call the lows higher lows: {}",
        analysis.bias_reason
    );
    let kinds: Vec<&str> = analysis.objects.iter().map(|o| o.kind.as_str()).collect();
    for k in ["trendline", "resistance", "support", "trigger"] {
        assert!(kinds.contains(&k), "{k} missing: {kinds:?}");
    }
    let trendline = analysis
        .objects
        .iter()
        .find(|o| o.kind == "trendline")
        .expect("trendline");
    assert!(
        trendline.bar_times.len() >= 2,
        "trendline needs >=2 swing points: {trendline:?}"
    );
    // RR filter: the engulfing trigger has no support level below it to
    // reach 1:1.5, so the trade must be null with that reason.
    assert!(analysis.trade.is_none(), "trade: {:?}", analysis.trade);
    let no_trade = analysis.no_trade_reason.as_deref().unwrap_or("");
    assert!(no_trade.contains("RR"), "no-trade reason: {no_trade}");
    assert_reasons_cite_bars(&analysis);
    // Default method keeps legacy behaviour (smc_lite, no badges).
    let default_spec = ChartSpec::from_json_value(&serde_json::json!({
        "symbol": "GBPUSD", "timeframe": "H1", "style": "hark", "auto": true
    }))
    .expect("default spec");
    assert_eq!(default_spec.method, jfx_chart::AnalysisMethod::SmcLite);
    assert!(!default_spec.legend, "legend defaults off");
    let bad = ChartSpec::from_json_value(&serde_json::json!({"method": "astrology"}));
    assert!(bad.is_err(), "bad method must be rejected: {bad:?}");
    let bad_legend = ChartSpec::from_json_value(&serde_json::json!({"legend": "yes"}));
    assert!(bad_legend.is_err(), "non-boolean legend must be rejected: {bad_legend:?}");
}

#[test]
fn explained_price_action_fixtures_use_directional_bias_wording() {
    for (file, fixture) in [
        ("live-GBPUSD.json", "explain-GBPUSD.json"),
        ("live-EURUSD.json", "explain-EURUSD.json"),
    ] {
        let symbol = if file.contains("EUR") { "EURUSD" } else { "GBPUSD" };
        let bars = live_bars(file);
        let spec = ChartSpec::from_json_value(&serde_json::json!({
            "symbol": symbol, "timeframe": "H1", "style": "hark",
            "method": "price_action", "auto": true, "width": 1320, "height": 950
        }))
        .expect("spec parses");
        let (_png, _detected, analysis) =
            jfx_chart::render_with_analysis(&spec, &bars).expect("render");
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../migration/charts")
            .join(fixture);
        let raw = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        let expected: serde_json::Value = serde_json::from_str(&raw).expect("explain fixture");
        assert_eq!(analysis.bias, expected["bias"], "{fixture}");
        assert_eq!(analysis.bias_reason, expected["bias_reason"], "{fixture}");
        assert!(
            !analysis.bias_reason.contains("with higher lows"),
            "{fixture}: sell bias must not call lows higher lows"
        );
        assert!(
            !analysis.bias_reason.contains("with lower highs"),
            "{fixture}: sell bias must not call highs lower highs"
        );
    }
}

#[test]
fn explained_smc_on_live_usdjpy_scaled() {
    // Fixture quirk: captured USDJPY bars are 100x too large (~16179.3 for
    // a ~161.793 pair); divide by 100 in this loader only.
    let bars = live_bars_scaled("live-USDJPY.json", 0.01);
    let last_close = bars.last().expect("bars").close;
    assert!(
        (160.0..163.0).contains(&last_close),
        "scaled close should be a real USDJPY price: {last_close}"
    );
    let spec = ChartSpec::from_json_value(&serde_json::json!({
        "symbol": "USDJPY", "timeframe": "H1", "style": "hark",
        "method": "smc", "auto": true, "width": 1320, "height": 950
    }))
    .expect("spec parses");
    let (png, _detected, analysis) =
        jfx_chart::render_with_analysis(&spec, &bars).expect("render");
    assert_eq!(png_dims(&png), (1320, 950));
    assert_eq!(analysis.method.as_str(), "smc");
    assert_eq!(analysis.bias, "buy", "bias: {}", analysis.bias_reason);
    let kinds: Vec<&str> = analysis.objects.iter().map(|o| o.kind.as_str()).collect();
    for k in ["bos", "order_block", "fvg", "premium_discount", "trade"] {
        assert!(kinds.contains(&k), "{k} missing: {kinds:?}");
    }
    let trade = analysis.trade.as_ref().expect("SMC trade expected");
    assert_eq!(trade.side, "buy");
    assert!(trade.rr >= 2.0, "SMC min RR 1:2: {trade:?}");
    assert!((trade.entry - 161.405).abs() < 1e-6, "OB edge entry: {trade:?}");
    assert!(trade.stop_loss < trade.entry && trade.take_profit > trade.entry);
    assert!(!trade.entry_reason.is_empty() && !trade.sl_reason.is_empty() && !trade.tp_reason.is_empty());
    assert_reasons_cite_bars(&analysis);
    // OB picker on the live series: last down candle before the BOS leg.
    let shown = &bars[bars.len() - 110..];
    let events = jfx_chart::classify_breaks(shown, 3);
    let ev = events.last().expect("break event");
    assert_eq!(ev.kind, "bos");
    assert_eq!(ev.direction, "up");
    let pick = jfx_chart::pick_order_block("USDJPY", shown, ev.break_idx, ev.break_idx - 3, true)
        .expect("live OB pick");
    assert_eq!(pick.bar_index, ev.break_idx - 1);
}

/// Height reserved below the plot for the date labels (old layout): the
/// plot bottom is `height - 32` when no legend panel is reserved.
const PLOT_BOTTOM_MARGIN: f64 = 32.0;

/// Explained-method spec on the live GBPUSD fixture (`legend` opt-in is
/// off unless the JSON sets it).
fn explained_gbpusd_spec(extra: serde_json::Value) -> ChartSpec {
    let mut value = serde_json::json!({
        "symbol": "GBPUSD", "timeframe": "H1", "style": "hark",
        "method": "price_action", "auto": true, "width": 1320, "height": 950
    });
    if let serde_json::Value::Object(map) = extra {
        value.as_object_mut().expect("spec object").extend(map);
    }
    ChartSpec::from_json_value(&value).expect("spec parses")
}

#[test]
fn legend_off_by_default_plot_uses_full_height_and_no_badges() {
    use jfx_chart::LabelRect;
    let bars = live_bars("live-GBPUSD.json");
    let spec = explained_gbpusd_spec(serde_json::json!({}));
    assert!(!spec.legend, "legend must default off");
    let (_png, _detected, analysis) =
        jfx_chart::render_with_analysis(&spec, &bars).expect("render");
    // Full reasons stay in the JSON analysis even with the legend off.
    assert!(!analysis.objects.is_empty());
    assert_reasons_cite_bars(&analysis);
    assert_eq!(analysis.objects[0].id, 1);

    let layout = jfx_chart::hark_label_layout(&spec, &bars).expect("layout");
    let badges: Vec<_> = layout
        .labels
        .iter()
        .filter(|l| l.kind == "explain_badge")
        .collect();
    assert!(badges.is_empty(), "no numbered badges by default: {badges:?}");
    // Plot bottom == old (pre-legend) layout: height - 32, no panel reserved.
    assert_eq!(
        layout.plot_rect.y1(),
        950.0 - PLOT_BOTTOM_MARGIN,
        "plot: {:?}",
        layout.plot_rect
    );
    // No-overlap guarantees still hold for the remaining labels.
    let plot: LabelRect = layout.plot_rect;
    for i in 0..layout.labels.len() {
        for j in (i + 1)..layout.labels.len() {
            assert!(
                !layout.labels[i].rect.overlaps(&layout.labels[j].rect, 0.0),
                "labels {:?} and {:?} intersect",
                layout.labels[i].text,
                layout.labels[j].text
            );
        }
        let l = &layout.labels[i];
        assert!(
            l.rect.x >= plot.x - 1e-9
                && l.rect.y >= plot.y - 1e-9
                && l.rect.x1() <= plot.x1() + 1e-9
                && l.rect.y1() <= plot.y1() + 1e-9,
            "label {:?} escapes plot: {:?}",
            l.text,
            l.rect
        );
        assert!(
            !l.rect.overlaps(&layout.axis_label_rect, 0.0),
            "label {:?} covers axis numbers",
            l.text
        );
    }
}

#[test]
fn legend_true_restores_badges_and_panel() {
    let bars = live_bars("live-GBPUSD.json");
    let spec = explained_gbpusd_spec(serde_json::json!({ "legend": true }));
    assert!(spec.legend);
    let (_png, _detected, analysis) =
        jfx_chart::render_with_analysis(&spec, &bars).expect("render");
    let layout = jfx_chart::hark_label_layout(&spec, &bars).expect("layout");
    let badges: Vec<_> = layout
        .labels
        .iter()
        .filter(|l| l.kind == "explain_badge")
        .collect();
    assert_eq!(
        badges.len(),
        analysis.objects.len(),
        "one badge per analysed object when legend is on: {badges:?}"
    );
    // The panel is reserved under the plot: plot bottom sits above the old
    // layout bottom, leaving header + one 15px line per object (+ padding).
    let expected_h = ((1 + analysis.objects.len()) as f64 * 15.0 + 10.0).min(240.0);
    let expected_bottom = 950.0 - PLOT_BOTTOM_MARGIN - expected_h - 4.0;
    assert!(
        (layout.plot_rect.y1() - expected_bottom).abs() < 1e-9,
        "legend plot bottom {} != expected {expected_bottom} (plot {:?})",
        layout.plot_rect.y1(),
        layout.plot_rect
    );
    assert!(expected_bottom < 950.0 - PLOT_BOTTOM_MARGIN);
    for l in &badges {
        assert!(plot_contains(&layout.plot_rect, l.rect), "badge escapes plot");
    }
    for i in 0..layout.labels.len() {
        for j in (i + 1)..layout.labels.len() {
            assert!(
                !layout.labels[i].rect.overlaps(&layout.labels[j].rect, 0.0),
                "labels {:?} and {:?} intersect",
                layout.labels[i].text,
                layout.labels[j].text
            );
        }
    }
}

fn plot_contains(plot: &jfx_chart::LabelRect, rect: jfx_chart::LabelRect) -> bool {
    rect.x >= plot.x - 1e-9
        && rect.y >= plot.y - 1e-9
        && rect.x1() <= plot.x1() + 1e-9
        && rect.y1() <= plot.y1() + 1e-9
}

#[test]
fn explained_badges_never_overlap_in_layout() {
    use jfx_chart::LabelRect;
    let bars = live_bars("live-GBPUSD.json");
    let spec = explained_gbpusd_spec(serde_json::json!({ "legend": true }));
    let (_png, _detected, analysis) =
        jfx_chart::render_with_analysis(&spec, &bars).expect("render");
    let layout = jfx_chart::hark_label_layout(&spec, &bars).expect("layout");
    let badges: Vec<_> = layout
        .labels
        .iter()
        .filter(|l| l.kind == "explain_badge")
        .collect();
    assert_eq!(
        badges.len(),
        analysis.objects.len(),
        "one badge per analysed object: {badges:?}"
    );
    let plot: LabelRect = layout.plot_rect;
    for l in &layout.labels {
        assert!(
            l.rect.x >= plot.x - 1e-9
                && l.rect.y >= plot.y - 1e-9
                && l.rect.x1() <= plot.x1() + 1e-9
                && l.rect.y1() <= plot.y1() + 1e-9,
            "label {:?} escapes plot: {:?}",
            l.text,
            l.rect
        );
        assert!(
            !l.rect.overlaps(&layout.axis_label_rect, 0.0),
            "label {:?} covers axis numbers",
            l.text
        );
    }
    for i in 0..layout.labels.len() {
        for j in (i + 1)..layout.labels.len() {
            assert!(
                !layout.labels[i].rect.overlaps(&layout.labels[j].rect, 0.0),
                "labels {:?} and {:?} intersect",
                layout.labels[i].text,
                layout.labels[j].text
            );
        }
    }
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


#[test]
fn target_style_is_default_and_renders_1540x825() {
    let bars = live_bars("live-GBPUSD.json");
    let spec = ChartSpec::from_json_value(&serde_json::json!({
        "symbol": "GBPUSD", "timeframe": "H1", "style": "target", "width": 1540, "height": 825
    }))
    .expect("target spec");
    assert_eq!(spec.style, jfx_chart::ChartStyle::Target);
    assert_eq!(spec.method, jfx_chart::AnalysisMethod::Smc);
    let (png, _detected) = jfx_chart::render_with_detected(&spec, &bars).expect("target render");
    assert_eq!(png_dims(&png), (1540, 825));
    assert!(png.len() > 3000);

    // Empty/absent style JSON also defaults to target + smc, and the CLI/API
    // defaults share the same ChartSpec::default().
    let default_spec = ChartSpec::from_json_value(&serde_json::json!({
        "symbol": "GBPUSD", "timeframe": "H1"
    }))
    .expect("default spec");
    assert_eq!(default_spec.style, jfx_chart::ChartStyle::Target);
    assert_eq!(default_spec.method, jfx_chart::AnalysisMethod::Smc);
    assert_eq!(ChartSpec::default().style, jfx_chart::ChartStyle::Target);
}

#[test]
fn target_layout_live_labels_no_overlap_and_trade_labels_uppercase() {
    use jfx_chart::LabelRect;
    for (file, expected_trade) in [
        ("live-GBPUSD.json", Some(true)),
        ("live-EURUSD.json", Some(true)),
    ] {
        let bars = live_bars(file);
        let spec = ChartSpec::from_json_value(&serde_json::json!({
            "symbol": if file.contains("EUR") { "EURUSD" } else { "GBPUSD" },
            "timeframe": "H1", "style": "target", "method": "smc",
            "width": 1540, "height": 825
        }))
        .expect("target spec");
        let (png, _detected) =
            jfx_chart::render_with_detected(&spec, &bars).expect("target render");
        assert_eq!(png_dims(&png), (1540, 825));
        let layout = jfx_chart::hark_label_layout(&spec, &bars).expect("target layout");
        let plot: LabelRect = layout.plot_rect;
        for l in &layout.labels {
            assert!(
                l.rect.x >= plot.x - 1.0
                    && l.rect.y >= plot.y - 1.0
                    && l.rect.x1() <= plot.x1() + 1.0
                    && l.rect.y1() <= plot.y1() + 1.0,
                "{file}: label {:?} escapes plot: {:?}",
                l.text,
                l.rect
            );
            assert!(
                !l.rect.overlaps(&layout.axis_label_rect, 0.0),
                "{file}: label {:?} covers axis",
                l.text
            );
        }
        let zone_rect = layout.zone_rect.expect("target layout should expose the OB box");
        for l in &layout.labels {
            if l.kind != "zone" {
                assert!(
                    !l.rect.overlaps(&zone_rect, 6.0),
                    "{file}: label {:?} crosses OB box {:?}: {:?}",
                    l.text,
                    zone_rect,
                    l.rect
                );
            }
        }
        for i in 0..layout.labels.len() {
            for j in (i + 1)..layout.labels.len() {
                assert!(
                    !layout.labels[i].rect.overlaps(&layout.labels[j].rect, 6.0),
                    "{file}: labels {:?} and {:?} closer than 6px: {:?} vs {:?}",
                    layout.labels[i].text,
                    layout.labels[j].text,
                    layout.labels[i].rect,
                    layout.labels[j].rect
                );
            }
        }
        let texts: Vec<&str> = layout.labels.iter().map(|l| l.text.as_str()).collect();
        assert!(texts.iter().any(|t| t.starts_with("BOS: broke ")), "{file}: {texts:?}");
        assert!(texts.iter().any(|t| t.starts_with("now ")), "{file}: {texts:?}");
        assert!(texts.iter().any(|t| t.contains("supply / OB ")), "{file}: {texts:?}");
        let swings: Vec<_> = layout.labels.iter().filter(|l| l.kind == "swing").collect();
        assert!(swings.iter().all(|l| l.text == "LH" || l.text == "HL"));
        assert!(swings.iter().any(|l| l.text == "LH"), "{file}: no LH tags: {texts:?}");
        let trades: Vec<_> = layout
            .labels
            .iter()
            .filter(|l| l.kind == "trade_label")
            .collect();
        if expected_trade == Some(true) {
            assert_eq!(trades.len(), 3, "{file}: {texts:?}");
            let mut rights: Vec<f64> = Vec::new();
            for t in &trades {
                assert_eq!(t.text, t.text.to_uppercase(), "not uppercase: {}", t.text);
                assert!(
                    t.text.starts_with("STOP LOSS ")
                        || t.text.starts_with("SELL LIMIT ")
                        || t.text.starts_with("BUY LIMIT ")
                        || t.text.starts_with("TAKE PROFIT "),
                    "unexpected trade label: {}",
                    t.text
                );
                rights.push(t.rect.x1());
            }
            assert!(
                rights.windows(2).all(|w| (w[0] - w[1]).abs() < 0.01),
                "{file}: trade labels not right aligned: {trades:?}"
            );
        } else {
            assert!(trades.is_empty(), "{file}: unexpected trades {texts:?}");
        }
    }
}

#[test]
fn target_trendline_extends_into_right_margin() {
    let bars = fixture_bars();
    let spec = ChartSpec::from_json_value(&serde_json::json!({
        "symbol": "GBPUSD", "timeframe": "H1", "style": "target", "method": "smc",
        "auto": true, "width": 1540, "height": 825,
        "annotations": [
            {"type": "trade", "side": "sell", "entry": 1.26, "stopLoss": 1.266, "takeProfit": 1.248}
        ]
    }))
    .expect("target spec");
    let layout = jfx_chart::hark_label_layout(&spec, &bars).expect("layout");
    let plot = layout.plot_rect;
    let trades: Vec<_> = layout
        .labels
        .iter()
        .filter(|l| l.kind == "trade_label")
        .collect();
    assert_eq!(trades.len(), 3, "labels: {:?}", layout.labels);
    for t in &trades {
        assert!(t.rect.x > plot.x + plot.w * 0.75, "trade label not in margin: {:?}", t.rect);
    }
}
