use super::*;

#[test]
fn both_tables_have_the_same_key_set() {
    let mut en: Vec<&str> = EN.iter().map(|(k, _)| *k).collect();
    let mut zh: Vec<&str> = ZH.iter().map(|(k, _)| *k).collect();
    en.sort_unstable();
    zh.sort_unstable();
    assert_eq!(en, zh, "en-US and zh-CN key sets differ");
}

#[test]
fn every_value_is_non_empty_and_not_a_key_leak() {
    for table in [EN, ZH] {
        for (key, value) in table {
            assert!(!value.is_empty(), "{key} has an empty translation");
            assert_ne!(
                *value, *key,
                "{key} leaks the key itself as its translation"
            );
        }
    }
}

#[test]
fn translate_resolves_every_key_in_both_languages() {
    for (key, _) in EN {
        for lang in Lang::ALL {
            let out = tr(lang, key);
            assert!(!out.is_empty(), "{key} empty in {lang:?}");
            assert_ne!(out, *key, "{key} leaks in {lang:?}");
        }
    }
}

/// Extract `{placeholder}` tokens from a translated string, in order.
fn placeholders(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}') else {
            break;
        };
        out.push(&rest[open + 1..open + close]);
        rest = &rest[open + close + 1..];
    }
    out
}

#[test]
fn placeholder_tokens_match_between_tables() {
    use std::collections::HashMap;
    assert_eq!(EN.len(), ZH.len(), "table sizes differ");
    let en: HashMap<&str, Vec<&str>> = EN.iter().map(|(k, v)| (*k, placeholders(v))).collect();
    let zh: HashMap<&str, Vec<&str>> = ZH.iter().map(|(k, v)| (*k, placeholders(v))).collect();
    assert_eq!(en.keys().len(), zh.keys().len(), "key sets differ");
    for (key, en_tokens) in &en {
        let zh_tokens = zh.get(key).unwrap_or_else(|| panic!("{key} missing in ZH"));
        assert_eq!(
            en_tokens, zh_tokens,
            "{key} placeholder tokens differ between languages"
        );
    }
}

#[test]
fn filled_templates_have_no_residual_placeholder() {
    // Every token the tables use today; fill each so a missed token shows
    // up as a residual `{...}` instead of shipping to the UI.
    const FILL: [(&str, &str); 19] = [
        ("{n}", "1"),
        ("{w}", "1"),
        ("{h}", "1"),
        ("{name}", "x"),
        ("{idx}", "0"),
        ("{id}", "1"),
        ("{combo}", "x"),
        ("{mode}", "x"),
        ("{suggest}", "x"),
        ("{code}", "1"),
        ("{err}", "x"),
        ("{path}", "x"),
        ("{version}", "1.0.0"),
        ("{url}", "x"),
        ("{error}", "x"),
        ("{pct}", "50"),
        ("{downloaded}", "1.0 MB"),
        ("{total}", "2.0 MB"),
        ("{speed}", "512.0 KB"),
    ];
    for table in [EN, ZH] {
        for (key, value) in table {
            let mut filled = value.to_string();
            for (token, subst) in FILL {
                filled = filled.replace(token, subst);
            }
            assert!(
                !filled.contains('{'),
                "{key} leaves a residual placeholder after fill"
            );
        }
    }
}

#[test]
fn cursor_names_resolve_in_both_languages() {
    for i in 0..19 {
        let key = format!("cursor.{i}");
        for lang in Lang::ALL {
            let out = tr(lang, &key);
            assert!(!out.is_empty(), "{key} empty in {lang:?}");
            assert_ne!(out, key, "{key} leaks in {lang:?}");
        }
    }
}

#[test]
fn emoji_anchor_and_palette_keys_resolve_in_both_languages() {
    for i in 0..61 {
        let key = format!("emoji.{i}");
        for lang in Lang::ALL {
            let out = tr(lang, &key);
            assert!(!out.is_empty(), "{key} empty in {lang:?}");
            assert_ne!(out, key, "{key} leaks in {lang:?}");
        }
    }
    for i in 0..9 {
        let key = format!("anchor.{i}");
        for lang in Lang::ALL {
            let out = tr(lang, &key);
            assert!(!out.is_empty(), "{key} empty in {lang:?}");
            assert_ne!(out, key, "{key} leaks in {lang:?}");
        }
    }
    for key in [
        "pal.black",
        "pal.white",
        "pal.red",
        "pal.green",
        "pal.blue",
        "pal.yellow",
        "pal.cyan",
        "pal.magenta",
        "pal.gray",
        "pal.dark_gray",
        "pal.light_red",
        "pal.light_green",
        "pal.light_blue",
        "pal.orange",
        "pal.purple",
        "pal.brown",
        "pal.gold",
        "pal.silver",
        "pal.teal",
        "draw.canvas",
        "draw.canvas_status",
    ] {
        for lang in Lang::ALL {
            let out = tr(lang, key);
            assert!(!out.is_empty(), "{key} empty in {lang:?}");
            assert_ne!(out, key, "{key} leaks in {lang:?}");
        }
    }
}

#[test]
fn language_no_round_trips_through_i8() {
    for lang in Lang::ALL {
        assert_eq!(Lang::from_i8(lang.as_i8()), Some(lang));
    }
    assert_eq!(Lang::from_i8(0), None);
    assert_eq!(Lang::from_i8(99), None);
}

#[test]
fn legacy_language_no_two_resolves_to_simplified() {
    // Compatibility regression: the original product stores 2 for
    // Simplified Chinese (live fsc.db carries LanguageNo=2; decompiled
    // TMainPanel.LanguageMenuPopup @ 0x787d88 loads FSC02.fslang = zh-CN).
    // A legacy config with 2 must keep Chinese, not fall back to English.
    assert_eq!(Lang::from_i8(2), Some(Lang::ZhCn));
    assert_eq!(Lang::from_i8(1), Some(Lang::EnUs));
    // 3 = Traditional in the original; folded into ZhCn until a zh-TW
    // table exists (documented residual in the PR).
    assert_eq!(Lang::from_i8(3), Some(Lang::ZhCn));
    assert_eq!(Lang::from_i8(0), None);
}

#[test]
fn lcid_branch_marks_chinese_otherwise_english() {
    // 0x0804 zh-CN, 0x0404 zh-TW, 0x0C04 zh-HK -> Chinese.
    for lcid in [0x0804u16, 0x0404, 0x0C04, 0x1004] {
        assert_eq!(lang_from_lcid(lcid), Lang::ZhCn, "LCID {lcid:#x}");
    }
    // 0x0409 en-US, 0x0412 ko-KR, anything else -> English.
    for lcid in [0x0409u16, 0x0412, 0x0415] {
        assert_eq!(lang_from_lcid(lcid), Lang::EnUs, "LCID {lcid:#x}");
    }
}

#[test]
fn resolve_prefers_explicit_choice_over_system() {
    let system = Lang::EnUs;
    assert_eq!(resolve_with(Some(1), system), Lang::EnUs);
    assert_eq!(resolve_with(Some(2), system), Lang::ZhCn);
    assert_eq!(resolve_with(Some(3), system), Lang::ZhCn);
    assert_eq!(resolve_with(None, system), system);
    assert_eq!(resolve_with(Some(0), system), system);
    assert_eq!(resolve_with(Some(99), system), system);
}

#[test]
fn zoom_labels_and_tooltip_keys_resolve_in_both_languages() {
    for lang in Lang::ALL {
        assert_eq!(tr(lang, "tb.zoom_out"), "-");
        assert_eq!(tr(lang, "tb.zoom_in"), "+");
        for key in [
            "tb.zoom_out_tip",
            "tb.zoom_in_tip",
            "prev.tab_close_tip",
            "prev.tab_new_tip",
            "panel.more_tip",
            "panel.close_tip",
            "tray.minimize",
        ] {
            let val = tr(lang, key);
            assert!(!val.is_empty(), "{key} empty in {lang:?}");
            assert_ne!(val, key, "{key} leaks in {lang:?}");
        }
    }
}
