// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

use std::path::PathBuf;

use wiregate_domain::config_file::ConfigFile;
use wiregate_domain::cps::{cps_payload_byte_size, scramble_cps_pattern};
use wiregate_domain::model::{Configuration, PeerDefaults};

fn corpus() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../test-corpora/wiregate")
}

#[test]
fn parses_golden_wireguard_config() {
    let path = corpus().join("wg_basic.conf");
    let config = Configuration::from_file("wg0", &path, &PeerDefaults::default()).unwrap();
    assert_eq!(config.listen_port, "51820");
    assert_eq!(config.peers.len(), 2);
    assert_eq!(config.peers[0].name, "laptop");
    assert_eq!(
        config.peers[0].allowed_ip,
        "10.66.66.2/32, fd42:42:42::2/128"
    );
    assert_eq!(config.peers[1].keepalive, 0);
    assert_eq!(config.protocol().as_str(), "wireguard");
    assert_eq!(config.address, "10.66.66.1/24, fd42:42:42::1/64");
    assert!(!config.has_tor());
}

#[test]
fn parses_golden_amnezia_config() {
    let path = corpus().join("awg_cps.conf");
    let config = Configuration::from_file("awg0", &path, &PeerDefaults::default()).unwrap();
    assert_eq!(config.protocol().as_str(), "amneziawg");
    assert_eq!(config.jc, "5");
    assert_eq!(config.i1, "<b 0x474554><c><r 16>");
    assert_eq!(config.peers.len(), 1);
    assert_eq!(config.peers[0].i5, "<b 0xabababababababab><r 100>");
}

#[test]
fn matches_python_cps_vectors() {
    let raw = std::fs::read_to_string(corpus().join("cps_vectors.json")).unwrap();
    let vectors: Vec<serde_json::Value> = serde_json::from_str(&raw).unwrap();
    for vector in vectors {
        let pattern = vector["pattern"].as_str().unwrap();
        let seed = vector["seed"].as_str().unwrap();
        let expected = vector["scrambled"].as_str().unwrap();
        let scrambled = scramble_cps_pattern(pattern, seed);
        assert_eq!(scrambled, expected, "seed {seed}");
        assert_eq!(
            cps_payload_byte_size(&scrambled),
            vector["size"].as_u64().unwrap() as usize
        );
    }
}

#[test]
fn untouched_config_round_trips_byte_for_byte() {
    let path = corpus().join("wg_basic.conf");
    let raw = std::fs::read_to_string(&path).unwrap();
    let config = ConfigFile::parse(&raw).unwrap();
    assert_eq!(config.render(), raw);
}

#[test]
fn dashboard_config_fixture_parses_with_configparser() {
    let path = corpus().join("dashboard.ini");
    let config = configparser::ini::Ini::new_cs();
    let mut config = config;
    config.load(path).unwrap();
    assert_eq!(
        config.get("Server", "wg_conf_path").as_deref(),
        Some("/opt/wiregate/wg-configs")
    );
    assert_eq!(config.get("Peers", "peer_MTU").as_deref(), Some("1420"));
    assert_eq!(config.get("LDAP", "enabled").as_deref(), Some("false"));
}
