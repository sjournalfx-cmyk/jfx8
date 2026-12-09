use super::*;

fn symbols() -> Vec<BrokerSymbol> {
    vec![
        BrokerSymbol {
            symbol_id: 1,
            symbol_name: "EURUSD".into(),
            digits: None,
        },
        BrokerSymbol {
            symbol_id: 2,
            symbol_name: "EURUSDm".into(),
            digits: None,
        },
        BrokerSymbol {
            symbol_id: 3,
            symbol_name: "USDJPY".into(),
            digits: Some(3),
        },
    ]
}

mod ported_from_ts {
    use super::*;

    #[test]
    fn pat_pattern_accepts_wellformed_and_rejects_others() {
        assert!(is_valid_pat_format(
            "jfx_pat_abcdefgh_1234567890ABCDEF1234567890abcdef"
        ));
        assert!(!is_valid_pat_format(
            "Bearer jfx_pat_abcdefgh_1234567890ABCDEF1234567890abcdef"
        ));
        assert!(!is_valid_pat_format("raw-ctrader-token"));
        assert!(!is_valid_pat_format(""));
    }

    #[test]
    fn extract_reads_all_headers_and_strips_bearer() {
        let h = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        assert_eq!(
            extract_raw_key(&h(&[("authorization", "Bearer abc123")])),
            "abc123"
        );
        assert_eq!(
            extract_raw_key(&h(&[("Authorization", "Bearer abc123")])),
            "abc123"
        );
        assert_eq!(
            extract_raw_key(&h(&[("x-api-key", "jfx_pat_x")])),
            "jfx_pat_x"
        );
        assert_eq!(extract_raw_key(&h(&[("x-access-token", "tok")])), "tok");
        assert_eq!(extract_raw_key(&h(&[])), "");
    }

    #[test]
    fn scopes_write_implies_read_never_reverse() {
        let has = |scopes: &[&str], req: &str| {
            check_scopes(
                &scopes.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
                req,
            )
        };
        assert!(has(&["trades:read"], "trades:read"));
        assert!(has(&["trades:write"], "trades:read"));
        assert!(has(&["trades:write"], "trades:write"));
        assert!(!has(&["trades:read"], "trades:write"));
        assert!(!has(&[], "trades:read"));
        assert!(has(&["checklists:write"], "checklists:read"));
        assert!(has(&["locks:write"], "locks:read"));
        assert!(has(&["account:read"], "account:read"));
        assert!(has(&["calendar:read"], "calendar:read"));
        assert!(!has(&["account:read"], "locks:read"));
        assert!(!has(&["checklists:read"], "checklists:write"));
        assert!(!has(&["locks:write"], "trades:read"));
        assert!(!has(&["trades:write"], "locks:write"));
    }

    #[test]
    fn resolve_prefers_exact_over_fuzzy() {
        let list = symbols();
        assert_eq!(
            resolve_symbol_id(&list, "EURUSD"),
            Some(ResolvedSymbol {
                symbol_id: 1,
                symbol_name: "EURUSD".into(),
                digits: 5
            })
        );
        assert_eq!(
            resolve_symbol_id(&list, "eur/usd"),
            Some(ResolvedSymbol {
                symbol_id: 1,
                symbol_name: "EURUSD".into(),
                digits: 5
            })
        );
        assert_eq!(
            resolve_symbol_id(&list, "USDJPY"),
            Some(ResolvedSymbol {
                symbol_id: 3,
                symbol_name: "USDJPY".into(),
                digits: 3
            })
        );
        let pro = vec![BrokerSymbol {
            symbol_id: 9,
            symbol_name: "EURUSD.pro".into(),
            digits: None,
        }];
        assert_eq!(
            resolve_symbol_id(&pro, "EURUSD").map(|r| r.symbol_id),
            Some(9)
        );
        assert_eq!(resolve_symbol_id(&list, "GBPXYZ"), None);
        assert_eq!(resolve_symbol_id(&list, ""), None);
        assert_eq!(resolve_symbol_id(&[], "EURUSD"), None);
    }

    #[test]
    fn suggest_returns_close_names() {
        let list = vec![
            BrokerSymbol {
                symbol_id: 1,
                symbol_name: "EURUSD".into(),
                digits: None,
            },
            BrokerSymbol {
                symbol_id: 2,
                symbol_name: "EURUSDm".into(),
                digits: None,
            },
            BrokerSymbol {
                symbol_id: 3,
                symbol_name: "GBPUSD".into(),
                digits: None,
            },
        ];
        assert_eq!(
            suggest_symbols(&list, "EURUS", 5),
            vec!["EURUSD", "EURUSDm"]
        );
        assert_eq!(suggest_symbols(&list, "ZZZ", 5), Vec::<String>::new());
    }

    #[test]
    fn order_canonicalization_is_stable_and_sensitive() {
        let base = OrderParams {
            account_id: 123,
            symbol_id: 1,
            side: "buy".into(),
            order_type: 1,
            volume_cents: 100_000,
            limit_price: None,
            stop_price: None,
            stop_loss: Some(1.075),
            take_profit: Some(1.095),
        };
        let upper = OrderParams {
            side: "BUY".into(),
            ..base.clone()
        };
        assert_eq!(
            canonical_order_params(&base),
            canonical_order_params(&upper)
        );
        assert_eq!(hash_order_params(&base), hash_order_params(&base.clone()));
        let h = hash_order_params(&base);
        assert_ne!(
            hash_order_params(&OrderParams {
                side: "sell".into(),
                ..base.clone()
            }),
            h
        );
        assert_ne!(
            hash_order_params(&OrderParams {
                volume_cents: 200_000,
                ..base.clone()
            }),
            h
        );
        assert_ne!(
            hash_order_params(&OrderParams {
                stop_loss: Some(1.076),
                ..base.clone()
            }),
            h
        );
        assert_ne!(
            hash_order_params(&OrderParams {
                account_id: 999,
                ..base.clone()
            }),
            h
        );
    }
}
