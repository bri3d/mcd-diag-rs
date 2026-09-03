use super::*;
use serde_json::json;

/// A `DidDef` exercising every format-aware spot: a TEXTTABLE leaf with
/// `JsonValue` compu-scale limits, a `Limit` constraint, a `default_value`
/// wrapper, and a nested `Dop`.
fn sample_did() -> DidDef {
    let leaf = LeafDop {
        coded_base_data_type: "A_UINT32".into(),
        bit_length: Some(8),
        compu_category: "TEXTTABLE".into(),
        compu_scales: vec![CompuScale {
            lower_limit: JsonValue(json!(0)),
            upper_limit: JsonValue(json!(1)),
            long_name: Some("OFF".into()),
            long_name_id: Some("MAS00001".into()),
            translated_name: Some("off".into()),
            coded_lower_limit: None,
            coded_upper_limit: None,
            physical_lower_limit: None,
            physical_upper_limit: None,
            formula: None,
        }],
        internal_constraint: Some(Constraint {
            lower_limit: Some(Limit::Closed {
                value: JsonValue(json!(0)),
            }),
            upper_limit: Some(Limit::Infinite),
            scale_constraints: vec![],
        }),
        ..LeafDop::default()
    };
    DidDef {
        did: 0x1234,
        long_name: Some("Sample".into()),
        long_name_id: None,
        translated_name: None,
        description: None,
        byte_position: None,
        bit_position: 0,
        structure: Structure {
            long_name: Some("Sample Structure".into()),
            description: None,
            byte_size: Some(1),
            parameters: vec![Parameter {
                long_name: Some("p0".into()),
                long_name_id: Some("SFT00001".into()),
                translated_name: Some("Engine electronics".into()),
                description: None,
                short_name: None,
                byte_position: Some(0),
                bit_position: 0,
                parameter_type: Some("VALUE".into()),
                default_value: Some(JsonValue(json!({ "data_type": "A_UINT32", "value": 3 }))),
                constant: None,
                sysparam: None,
                request_byte_position: None,
                byte_length: None,
                dop: Some(Dop::Leaf(Box::new(leaf))),
            }],
        },
    }
}

#[test]
fn json_shape_is_unchanged() {
    let did = sample_did();
    let text = serde_json::to_string(&did).unwrap();
    // `Dop` / `Limit` stay internally tagged in JSON.
    assert!(text.contains(r#""type":"DOP""#), "{text}");
    assert!(text.contains(r#""type":"CLOSED""#), "{text}");
    assert!(text.contains(r#""type":"INFINITE""#), "{text}");
    // `JsonValue` stays a bare value, `CanAddresses` a hex string.
    assert!(text.contains(r#""value":3"#), "{text}");
    // Resolved ODIS names ride alongside the MCD engineering names.
    assert!(
        text.contains(r#""translated_name":"Engine electronics""#),
        "{text}"
    );

    let back: DidDef = serde_json::from_str(&text).unwrap();
    assert_eq!(
        serde_json::to_value(&did).unwrap(),
        serde_json::to_value(&back).unwrap()
    );
}

#[test]
fn postcard_roundtrips_to_identical_json() {
    let did = sample_did();
    let bytes = postcard::to_stdvec(&did).unwrap();
    let back: DidDef = postcard::from_bytes(&bytes).unwrap();
    // The binary round-trip must reproduce exactly the same logical value.
    assert_eq!(
        serde_json::to_value(&did).unwrap(),
        serde_json::to_value(&back).unwrap()
    );
}

#[test]
fn postcard_routing_table_roundtrips() {
    let mut table = RoutingTable {
        platform: "VW37X".into(),
        ..RoutingTable::default()
    };
    let uds = CanAddresses {
        tx: 0x7E0,
        rx: 0x7E8,
        ..Default::default()
    };
    let kwp = CanAddresses {
        tx: 0x200,
        rx: 0x201,
        protocol: Protocol::Kwp2000Tp20,
        tp20: Some(Tp20Addressing {
            dest: 0x01,
            setup_id: 0x200,
            ecu_tx_id: 0x300,
        }),
        doip: None,
        func_tx: None,
    };
    let doip = CanAddresses {
        tx: 0x17FC0076,
        rx: 0x17FE0076,
        doip: Some(DoIpAddressing {
            ecu_address: 0x3076,
            tester_address: 0x0E80,
        }),
        ..Default::default()
    };
    table.addresses.insert("BV_X".into(), uds);
    table.addresses.insert("BV_KWP".into(), kwp);
    table.addresses.insert("BV_ETH".into(), doip);
    let link = LogicalLink {
        short_name: Some("LL_X".into()),
        long_name: Some("X UDS".into()),
        long_name_id: Some("SFT00001".into()),
        translated_name: Some("Engine electronics".into()),
    };
    table.links.insert("BV_X".into(), link.clone());
    let bytes = postcard::to_stdvec(&table).unwrap();
    let back: RoutingTable = postcard::from_bytes(&bytes).unwrap();
    assert_eq!(back.addresses["BV_X"], uds);
    assert_eq!(back.addresses["BV_KWP"], kwp);
    assert_eq!(back.addresses["BV_ETH"], doip);
    assert_eq!(back.links["BV_X"], link);
}

#[test]
fn a_doip_address_is_hex_in_json_and_native_in_postcard() {
    let addr = CanAddresses {
        tx: 0x17FC0076,
        rx: 0x17FE0076,
        doip: Some(DoIpAddressing {
            ecu_address: 0x3076,
            tester_address: 0x0E80,
        }),
        ..Default::default()
    };
    let json = serde_json::to_value(addr).unwrap();
    assert_eq!(json["doip"]["ecu_address"], "0x3076");
    assert_eq!(json["doip"]["tester_address"], "0x0E80");
    assert_eq!(serde_json::from_value::<CanAddresses>(json).unwrap(), addr);

    let bytes = postcard::to_stdvec(&addr).unwrap();
    assert_eq!(postcard::from_bytes::<CanAddresses>(&bytes).unwrap(), addr);
}

#[test]
fn routing_table_without_links_still_loads() {
    // Tables written before logical links were extracted omit `links`.
    let json = r#"{"platform":"X","addresses":{}}"#;
    let table: RoutingTable = serde_json::from_str(json).unwrap();
    assert!(table.links.is_empty());
}

#[test]
fn routing_entry_without_protocol_field_defaults_to_uds() {
    // Tables written before TP2.0/DoIP support omit these fields.
    let addr: CanAddresses = serde_json::from_str(r#"{"tx":"0x7E0","rx":"0x7E8"}"#).unwrap();
    assert_eq!(addr.protocol, Protocol::Uds);
    assert_eq!(addr.tp20, None);
    assert_eq!(addr.doip, None);
}
