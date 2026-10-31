// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

use dioxus::prelude::*;
use serde_json::{json, Value};
use wiregate_client::ApiClient;
use wiregate_types::{ConfigurationDto, PeerDto};

use crate::api;
use crate::auth::use_api;
use crate::components::{
    ConfirmDialog, Icon, LineSeries, Modal, ProtocolBadge, QrCodeImage, Spinner, SvgLineChart,
    TextArea, TextField, Toggle,
};
use crate::i18n::use_i18n;
use crate::platform::sleep_ms;
use crate::router::Route;
use crate::toast::use_toasts;
use crate::use_services;
use crate::util::{friendly_date, truncate};

struct ConfigState {
    configuration: ConfigurationDto,
    peers: Vec<PeerDto>,
    restricted: Vec<PeerDto>,
}

async fn fetch_state(api: &ApiClient, configuration: &str) -> Result<ConfigState, String> {
    let envelope = api
        .get_query(api::CONFIG_INFO, &[("configurationName", configuration)])
        .await
        .map_err(|error| error.message())?;
    let data = api::envelope(envelope)?;
    let configuration = serde_json::from_value::<ConfigurationDto>(
        data.get("configurationInfo")
            .cloned()
            .unwrap_or(Value::Null),
    )
    .map_err(|error| format!("Unable to read configuration: {error}"))?;
    let peers = serde_json::from_value::<Vec<PeerDto>>(
        data.get("configurationPeers")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new())),
    )
    .unwrap_or_default();
    let restricted = serde_json::from_value::<Vec<PeerDto>>(
        data.get("configurationRestrictedPeers")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new())),
    )
    .unwrap_or_default();
    Ok(ConfigState {
        configuration,
        peers,
        restricted,
    })
}

fn is_online(peer: &PeerDto) -> bool {
    peer.status.eq_ignore_ascii_case("running")
        || (!peer.latest_handshake.is_empty()
            && peer.latest_handshake != "N/A"
            && peer.latest_handshake != "0")
}

fn push_history(signal: &mut Signal<Vec<f64>>, value: f64) {
    let mut values = signal.write();
    values.push(value);
    if values.len() > 30 {
        let overflow = values.len() - 30;
        values.drain(0..overflow);
    }
}

fn peer_totals(peer: &PeerDto) -> (f64, f64) {
    (
        peer.cumu_receive + peer.total_receive,
        peer.cumu_sent + peer.total_sent,
    )
}

fn gb(value: f64) -> String {
    if value > 0.0 {
        format!("{value:.4}")
    } else {
        "0".to_string()
    }
}

fn peer_label(peer: &PeerDto) -> String {
    if peer.name.trim().is_empty() {
        truncate(&peer.id, 18)
    } else {
        peer.name.clone()
    }
}

#[component]
pub fn PeersPage(configuration: String) -> Element {
    let api = use_api();
    let services = use_services();
    let i18n = use_i18n();
    let toasts = use_toasts();
    let config_name = configuration.clone();

    let config_state = use_signal(|| Option::<ConfigurationDto>::None);
    let mut peers = use_signal(Vec::<PeerDto>::new);
    let mut restricted = use_signal(Vec::<PeerDto>::new);
    let loading = use_signal(|| true);
    let mut error = use_signal(|| Option::<String>::None);
    let action_busy = use_signal(|| Option::<String>::None);
    let config_toggling = use_signal(|| false);

    // Configuration header, peer toolbar and lightweight chart history.
    let mut sort_key = use_signal(|| "name".to_string());
    let mut sort_open = use_signal(|| false);
    let mut interval_open = use_signal(|| false);
    let mut refresh_interval = use_signal(|| 5000_u64);
    let mut search_open = use_signal(|| false);
    let mut search_value = use_signal(String::new);
    let usage_history = use_signal(Vec::<f64>::new);
    let received_history = use_signal(Vec::<f64>::new);
    let sent_history = use_signal(Vec::<f64>::new);
    let tcp_routes = use_signal(|| Vec::<Value>::new());
    let cloudflare_routes = use_signal(|| Vec::<Value>::new());

    // Add peer
    let mut add_open = use_signal(|| false);
    let mut add_bulk = use_signal(|| false);
    let add_bulk_amount = use_signal(|| "1".to_string());
    let add_name = use_signal(String::new);
    let mut add_ip = use_signal(String::new);
    let add_dns = use_signal(|| "1.1.1.1".to_string());
    let add_endpoint_allowed = use_signal(|| "0.0.0.0/0, ::/0".to_string());
    let add_mtu = use_signal(|| "1420".to_string());
    let add_keepalive = use_signal(|| "0".to_string());
    let add_psk = use_signal(|| false);
    let add_tunnel = use_signal(|| false);
    let available_ips = use_signal(Vec::<String>::new);
    let add_busy = use_signal(|| false);

    // Edit peer
    let mut edit_open = use_signal(|| false);
    let mut edit_original = use_signal(|| Option::<PeerDto>::None);
    let mut edit_name = use_signal(String::new);
    let mut edit_ip = use_signal(String::new);
    let mut edit_dns = use_signal(String::new);
    let mut edit_endpoint_allowed = use_signal(String::new);
    let mut edit_mtu = use_signal(|| "1420".to_string());
    let mut edit_keepalive = use_signal(|| "0".to_string());
    let mut edit_private_key = use_signal(String::new);
    let mut edit_psk = use_signal(String::new);
    let mut edit_tunnel = use_signal(|| false);
    let edit_busy = use_signal(|| false);

    // QR / download
    let view_open = use_signal(|| false);
    let viewing = use_signal(|| Option::<(String, String, String)>::None);

    // Delete / restrict
    let mut delete_open = use_signal(|| false);
    let mut delete_target = use_signal(|| Option::<PeerDto>::None);
    let delete_busy = use_signal(|| false);

    // Share
    let mut share_open = use_signal(|| false);
    let mut share_peer = use_signal(|| Option::<PeerDto>::None);
    let share_days = use_signal(|| "7".to_string());
    let mut share_url = use_signal(String::new);
    let share_busy = use_signal(|| false);

    // Configuration settings
    let mut config_edit_open = use_signal(|| false);
    let mut config_edit_address = use_signal(String::new);
    let mut config_edit_port = use_signal(String::new);
    let mut config_edit_private_key = use_signal(String::new);
    let mut config_edit_pre_up = use_signal(String::new);
    let mut config_edit_post_up = use_signal(String::new);
    let mut config_edit_pre_down = use_signal(String::new);
    let mut config_edit_post_down = use_signal(String::new);
    let config_edit_busy = use_signal(|| false);

    // Initial + periodic refresh keeps handshakes and totals current. The
    // dashboard WebSocket does not push per-peer updates in the Rust backend.
    let api_poll = api.clone();
    use_future(move || {
        let api = api_poll.clone();
        let configuration = config_name.clone();
        async move {
            let mut config_state = config_state;
            let mut peers = peers;
            let mut restricted = restricted;
            let mut loading = loading;
            let mut error = error;
            let mut usage_history = usage_history;
            let mut received_history = received_history;
            let mut sent_history = sent_history;
            let mut tcp_routes = tcp_routes;
            let mut cloudflare_routes = cloudflare_routes;
            let mut tick = 0_u64;
            loop {
                let state = match fetch_state(&api, &configuration).await {
                    Ok(state) => {
                        error.set(None);
                        Some(state)
                    }
                    Err(message) => {
                        error.set(Some(message));
                        None
                    }
                };

                if let Some(state) = state {
                    let usage = state
                        .peers
                        .iter()
                        .map(|peer| {
                            let (receive, sent) = peer_totals(peer);
                            receive + sent
                        })
                        .sum::<f64>();
                    push_history(&mut usage_history, usage);

                    let running = state.configuration.status;
                    if running {
                        if let Ok(envelope) = api
                            .get_query(
                                api::CONFIG_REALTIME,
                                &[("configurationName", configuration.as_str())],
                            )
                            .await
                        {
                            if let Ok(data) = api::envelope(envelope) {
                                push_history(&mut received_history, api::f64_at(&data, &["recv"]));
                                push_history(&mut sent_history, api::f64_at(&data, &["sent"]));
                            }
                        }
                    } else {
                        push_history(&mut received_history, 0.0);
                        push_history(&mut sent_history, 0.0);
                    }

                    config_state.set(Some(state.configuration));
                    peers.set(state.peers);
                    restricted.set(state.restricted);
                }

                if tick % 6 == 0 {
                    if let Ok(envelope) = api.get(api::TCP_TUNNEL_ROUTES).await {
                        if let Ok(data) = api::envelope(envelope) {
                            tcp_routes.set(data.as_array().cloned().unwrap_or_default());
                        }
                    }
                    if let Ok(envelope) = api.get(api::CLOUDFLARE_STATUS).await {
                        if let Ok(data) = api::envelope(envelope) {
                            cloudflare_routes.set(
                                data.get("routes")
                                    .and_then(Value::as_array)
                                    .cloned()
                                    .unwrap_or_default(),
                            );
                        }
                    }
                }
                tick += 1;

                loading.set(false);
                sleep_ms(refresh_interval().max(1000)).await;
            }
        }
    });

    let api_add = api.clone();
    let api_ips = api.clone();
    let api_edit = api.clone();
    let api_delete = api.clone();
    let api_restrict = api.clone();
    let api_allow = api.clone();
    let api_download = api.clone();
    let api_peer_file = api.clone();
    let api_share = api.clone();
    let api_toggle_config = api.clone();
    let api_download_all = api.clone();
    let api_config_edit = api.clone();
    let services_download = services.clone();
    let services_download_all = services.clone();
    let services_download_peer = services.clone();
    let services_share = services.clone();
    let services_share_platform = services.platform.clone();
    let config_add = configuration.clone();
    let config_add_two = configuration.clone();
    let config_edit = configuration.clone();
    let config_delete = configuration.clone();
    let config_restrict = configuration.clone();
    let config_allow = configuration.clone();
    let config_download = configuration.clone();
    let config_download_all = configuration.clone();
    let config_peer_file = configuration.clone();
    let config_share_url = configuration.clone();

    let on_open_add = EventHandler::new(move |_: ()| {
        let api = api_ips.clone();
        let configuration = config_add.clone();
        let mut available_ips = available_ips;
        let mut add_open = add_open;
        let mut add_name = add_name;
        let mut add_ip = add_ip;
        let mut add_bulk = add_bulk;
        let mut add_busy = add_busy;
        spawn(async move {
            add_busy.set(true);
            if let Ok(envelope) = api
                .get(&format!("/api/getAvailableIPs/{configuration}"))
                .await
            {
                if let Ok(data) = api::envelope(envelope) {
                    if let Ok(items) = serde_json::from_value::<Vec<String>>(data) {
                        let first = items
                            .iter()
                            .find(|item| item.contains('.'))
                            .cloned()
                            .or_else(|| items.first().cloned())
                            .unwrap_or_default();
                        add_ip.set(first);
                        available_ips.set(items);
                    }
                }
            }
            add_name.set(String::new());
            add_bulk.set(false);
            add_open.set(true);
            add_busy.set(false);
        });
    });

    let on_add = EventHandler::new(move |_: ()| {
        let api = api_add.clone();
        let configuration = config_add_two.clone();
        let mut add_busy = add_busy;
        let mut add_open = add_open;
        let mut error = error;
        let toasts = toasts;
        let bulk = *add_bulk.read();
        let amount = add_bulk_amount.read().parse::<i64>().unwrap_or(1);
        let name = add_name.read().trim().to_string();
        let ips = add_ip
            .read()
            .split(',')
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .collect::<Vec<_>>();
        let dns = add_dns.read().trim().to_string();
        let endpoint_allowed = add_endpoint_allowed.read().trim().to_string();
        let mtu = add_mtu.read().parse::<i64>().unwrap_or(1420);
        let keepalive = add_keepalive.read().parse::<i64>().unwrap_or(0);
        let psk = *add_psk.read();
        let tunnel = *add_tunnel.read();
        if !bulk && ips.is_empty() {
            error.set(Some(i18n.tr("Select at least one allowed IP")));
            return;
        }
        if bulk && amount < 1 {
            error.set(Some(i18n.tr("Enter how many peers to add")));
            return;
        }
        add_busy.set(true);
        error.set(None);
        spawn(async move {
            let mut payload = json!({
                "bulkAdd": bulk,
                "bulkAddAmount": amount,
                "preshared_key_bulkAdd": psk,
                "name": name,
                "allowed_ips": ips,
                "DNS": dns,
                "endpoint_allowed_ip": endpoint_allowed,
                "mtu": mtu,
                "keepalive": keepalive,
                "wgtcptunnel_enabled": tunnel,
            });
            if !bulk {
                let private_key = wiregate_domain::keys::generate_private_key();
                let public_key =
                    wiregate_domain::keys::public_key(&private_key).unwrap_or_default();
                if let Some(object) = payload.as_object_mut() {
                    object.insert("private_key".into(), Value::String(private_key));
                    object.insert("public_key".into(), Value::String(public_key));
                    object.insert(
                        "preshared_key".into(),
                        Value::String(if psk {
                            wiregate_domain::keys::generate_preshared_key()
                        } else {
                            String::new()
                        }),
                    );
                }
            }
            let path = api::add_peers(&configuration);
            match api.post(&path, payload).await {
                Ok(envelope) => match api::envelope(envelope) {
                    Ok(_) => {
                        add_open.set(false);
                        add_busy.set(false);
                        toasts.success(if bulk {
                            format!("Added {amount} peers")
                        } else {
                            "Peer added".to_string()
                        });
                        if let Ok(state) = fetch_state(&api, &configuration).await {
                            peers.set(state.peers);
                            restricted.set(state.restricted);
                        }
                    }
                    Err(message) => {
                        add_busy.set(false);
                        toasts.danger(message.clone());
                        error.set(Some(message));
                    }
                },
                Err(api_error) => {
                    add_busy.set(false);
                    let message = api_error.message();
                    toasts.danger(message.clone());
                    error.set(Some(message));
                }
            }
        });
    });

    let on_edit = EventHandler::new(move |peer: PeerDto| {
        edit_original.set(Some(peer.clone()));
        edit_name.set(peer.name.clone());
        edit_ip.set(peer.allowed_ip.clone());
        edit_dns.set(peer.dns.clone());
        edit_endpoint_allowed.set(peer.endpoint_allowed_ip.clone());
        edit_mtu.set(peer.mtu.to_string());
        edit_keepalive.set(peer.keepalive.to_string());
        edit_private_key.set(peer.private_key.clone());
        edit_psk.set(peer.preshared_key.clone());
        edit_tunnel.set(peer.wgtcptunnel_enabled);
        edit_open.set(true);
    });

    let on_save_edit = EventHandler::new(move |_: ()| {
        let Some(original) = edit_original() else {
            return;
        };
        let api = api_edit.clone();
        let configuration = config_edit.clone();
        let mut edit_busy = edit_busy;
        let mut edit_open = edit_open;
        let mut error = error;
        let toasts = toasts;
        let mut payload = json!({
            "id": original.id,
            "name": edit_name.read().trim(),
            "allowed_ip": edit_ip.read().trim(),
            "DNS": edit_dns.read().trim(),
            "endpoint_allowed_ip": edit_endpoint_allowed.read().trim(),
            "mtu": edit_mtu.read().parse::<i64>().unwrap_or(1420),
            "keepalive": edit_keepalive.read().parse::<i64>().unwrap_or(0),
            "wgtcptunnel_enabled": *edit_tunnel.read(),
        });
        if !edit_private_key.read().trim().is_empty() {
            if let Some(object) = payload.as_object_mut() {
                object.insert(
                    "private_key".into(),
                    Value::String(edit_private_key.read().trim().to_string()),
                );
                object.insert(
                    "preshared_key".into(),
                    Value::String(edit_psk.read().trim().to_string()),
                );
            }
        }
        edit_busy.set(true);
        spawn(async move {
            let path = api::update_peer_settings(&configuration);
            match api.post(&path, payload).await {
                Ok(envelope) => match api::envelope(envelope) {
                    Ok(_) => {
                        edit_open.set(false);
                        edit_busy.set(false);
                        toasts.success("Peer settings saved");
                        if let Ok(state) = fetch_state(&api, &configuration).await {
                            peers.set(state.peers);
                            restricted.set(state.restricted);
                        }
                    }
                    Err(message) => {
                        edit_busy.set(false);
                        toasts.danger(message.clone());
                        error.set(Some(message));
                    }
                },
                Err(api_error) => {
                    edit_busy.set(false);
                    let message = api_error.message();
                    toasts.danger(message.clone());
                    error.set(Some(message));
                }
            }
        });
    });

    let on_delete_request = EventHandler::new(move |peer: PeerDto| {
        delete_target.set(Some(peer));
        delete_open.set(true);
    });

    let on_delete_confirm = EventHandler::new(move |_: ()| {
        let Some(peer) = delete_target() else {
            return;
        };
        let api = api_delete.clone();
        let configuration = config_delete.clone();
        let mut delete_busy = delete_busy;
        let mut delete_open = delete_open;
        let mut error = error;
        let toasts = toasts;
        delete_busy.set(true);
        spawn(async move {
            let path = api::delete_peers(&configuration);
            match api.post(&path, json!({ "peers": [peer.id] })).await {
                Ok(envelope) => match api::envelope(envelope) {
                    Ok(_) => {
                        delete_open.set(false);
                        delete_busy.set(false);
                        toasts.success("Peer deleted");
                        if let Ok(state) = fetch_state(&api, &configuration).await {
                            peers.set(state.peers);
                            restricted.set(state.restricted);
                        }
                    }
                    Err(message) => {
                        delete_busy.set(false);
                        toasts.danger(message.clone());
                        error.set(Some(message));
                    }
                },
                Err(api_error) => {
                    delete_busy.set(false);
                    let message = api_error.message();
                    toasts.danger(message.clone());
                    error.set(Some(message));
                }
            }
        });
    });

    let on_restrict = EventHandler::new(move |peer: PeerDto| {
        let api = api_restrict.clone();
        let configuration = config_restrict.clone();
        let mut action_busy = action_busy;
        let mut error = error;
        let toasts = toasts;
        action_busy.set(Some(peer.id.clone()));
        spawn(async move {
            let path = api::restrict_peers(&configuration);
            match api.post(&path, json!({ "peers": [peer.id] })).await {
                Ok(envelope) => match api::envelope(envelope) {
                    Ok(_) => {
                        toasts.success("Peer access restricted");
                        if let Ok(state) = fetch_state(&api, &configuration).await {
                            peers.set(state.peers);
                            restricted.set(state.restricted);
                        }
                    }
                    Err(message) => {
                        toasts.danger(message.clone());
                        error.set(Some(message));
                    }
                },
                Err(api_error) => {
                    let message = api_error.message();
                    toasts.danger(message.clone());
                    error.set(Some(message));
                }
            }
            action_busy.set(None);
        });
    });

    let on_allow = EventHandler::new(move |peer: PeerDto| {
        let api = api_allow.clone();
        let configuration = config_allow.clone();
        let mut action_busy = action_busy;
        let mut error = error;
        let toasts = toasts;
        action_busy.set(Some(peer.id.clone()));
        spawn(async move {
            let path = api::allow_peers(&configuration);
            match api.post(&path, json!({ "peers": [peer.id] })).await {
                Ok(envelope) => match api::envelope(envelope) {
                    Ok(_) => {
                        toasts.success("Peer access restored");
                        if let Ok(state) = fetch_state(&api, &configuration).await {
                            peers.set(state.peers);
                            restricted.set(state.restricted);
                        }
                    }
                    Err(message) => {
                        toasts.danger(message.clone());
                        error.set(Some(message));
                    }
                },
                Err(api_error) => {
                    let message = api_error.message();
                    toasts.danger(message.clone());
                    error.set(Some(message));
                }
            }
            action_busy.set(None);
        });
    });

    let on_view = EventHandler::new(move |peer: PeerDto| {
        let api = api_download.clone();
        let configuration = config_download.clone();
        let mut viewing = viewing;
        let mut view_open = view_open;
        let mut error = error;
        spawn(async move {
            let path = api::download_peer(&configuration);
            match api.get_query(&path, &[("id", peer.id.as_str())]).await {
                Ok(envelope) => match api::envelope(envelope) {
                    Ok(data) => {
                        let file_name = api::string_at(&data, &["fileName"]);
                        let file = api::string_at(&data, &["file"]);
                        viewing.set(Some((peer_label(&peer), file_name, file)));
                        view_open.set(true);
                    }
                    Err(message) => error.set(Some(message)),
                },
                Err(api_error) => error.set(Some(api_error.message())),
            }
        });
    });

    let on_download_peer = EventHandler::new(move |peer: PeerDto| {
        let api = api_peer_file.clone();
        let configuration = config_peer_file.clone();
        let platform = services_download_peer.platform.clone();
        let toasts = toasts;
        spawn(async move {
            let path = api::download_peer(&configuration);
            match api.get_query(&path, &[("id", peer.id.as_str())]).await {
                Ok(envelope) => match api::envelope(envelope) {
                    Ok(data) => {
                        let file_name = api::string_at(&data, &["fileName"]);
                        let file = api::string_at(&data, &["file"]);
                        if file.is_empty() {
                            toasts.danger("The peer configuration is empty".to_string());
                        } else {
                            platform.download_bytes(
                                &format!(
                                    "{}.conf",
                                    if file_name.is_empty() {
                                        peer_label(&peer)
                                    } else {
                                        file_name
                                    }
                                ),
                                file.as_bytes(),
                                "text/plain",
                            );
                            toasts.success("Peer download started");
                        }
                    }
                    Err(message) => toasts.danger(message),
                },
                Err(api_error) => toasts.danger(api_error.message()),
            }
        });
    });

    let on_share = EventHandler::new(move |peer: PeerDto| {
        share_peer.set(Some(peer));
        share_url.set(String::new());
        share_open.set(true);
    });

    let on_toggle_config = EventHandler::new(move |_: ()| {
        let Some(config) = config_state() else {
            return;
        };
        let api = api_toggle_config.clone();
        let name = config.name.clone();
        let mut config_state = config_state;
        let mut config_toggling = config_toggling;
        let mut error = error;
        let toasts = toasts;
        config_toggling.set(true);
        spawn(async move {
            match api
                .get_query(api::CONFIG_TOGGLE, &[("configurationName", name.as_str())])
                .await
            {
                Ok(envelope) => match api::envelope(envelope) {
                    Ok(value) => {
                        let status = value.as_bool().unwrap_or(false);
                        {
                            let mut state = config_state.write();
                            if let Some(config) = state.as_mut() {
                                config.status = status;
                            }
                        }
                        toasts.success(format!(
                            "{name} {}",
                            if status { "is on" } else { "is off" }
                        ));
                    }
                    Err(message) => {
                        toasts.danger(message.clone());
                        error.set(Some(message));
                    }
                },
                Err(api_error) => {
                    let message = api_error.message();
                    toasts.danger(message.clone());
                    error.set(Some(message));
                }
            }
            config_toggling.set(false);
        });
    });

    let on_open_config = EventHandler::new(move |_: ()| {
        let Some(config) = config_state() else {
            return;
        };
        config_edit_address.set(config.address.clone());
        config_edit_port.set(config.listen_port.clone());
        config_edit_private_key.set(config.private_key.clone());
        config_edit_pre_up.set(config.pre_up.clone());
        config_edit_post_up.set(config.post_up.clone());
        config_edit_pre_down.set(config.pre_down.clone());
        config_edit_post_down.set(config.post_down.clone());
        config_edit_open.set(true);
    });

    let on_save_config = EventHandler::new(move |_: ()| {
        let Some(config) = config_state() else {
            return;
        };
        let api = api_config_edit.clone();
        let mut config_edit_open = config_edit_open;
        let mut config_edit_busy = config_edit_busy;
        let mut config_state = config_state;
        let mut error = error;
        let toasts = toasts;
        let payload = json!({
            "Name": config.name,
            "Address": config_edit_address.read().trim(),
            "ListenPort": config_edit_port.read().trim(),
            "PrivateKey": config_edit_private_key.read().trim(),
            "PreUp": config_edit_pre_up.read().trim(),
            "PostUp": config_edit_post_up.read().trim(),
            "PreDown": config_edit_pre_down.read().trim(),
            "PostDown": config_edit_post_down.read().trim(),
        });
        config_edit_busy.set(true);
        spawn(async move {
            match api.post(api::CONFIG_UPDATE, payload).await {
                Ok(envelope) => match api::envelope(envelope) {
                    Ok(data) => {
                        if let Ok(updated) =
                            serde_json::from_value::<ConfigurationDto>(data.clone())
                        {
                            config_state.set(Some(updated));
                        }
                        config_edit_busy.set(false);
                        config_edit_open.set(false);
                        toasts.success("Configuration saved");
                    }
                    Err(message) => {
                        config_edit_busy.set(false);
                        toasts.danger(message.clone());
                        error.set(Some(message));
                    }
                },
                Err(api_error) => {
                    config_edit_busy.set(false);
                    let message = api_error.message();
                    toasts.danger(message.clone());
                    error.set(Some(message));
                }
            }
        });
    });

    let on_download_all = EventHandler::new(move |_: ()| {
        let api = api_download_all.clone();
        let configuration = config_download_all.clone();
        let platform = services_download_all.platform.clone();
        let toasts = toasts;
        spawn(async move {
            match api.get(&api::download_all_peers(&configuration)).await {
                Ok(envelope) => match api::envelope(envelope) {
                    Ok(Value::Array(files)) => {
                        let mut count = 0;
                        for file in files {
                            let name = api::string_at(&file, &["fileName"]);
                            let contents = api::string_at(&file, &["file"]);
                            if contents.is_empty() {
                                continue;
                            }
                            platform.download_bytes(
                                &format!("{}.conf", if name.is_empty() { "peer" } else { &name }),
                                contents.as_bytes(),
                                "text/plain",
                            );
                            count += 1;
                        }
                        if count == 0 {
                            toasts.danger("No peer configurations were returned".to_string());
                        } else {
                            toasts.success(format!("Downloading {count} peer configurations"));
                        }
                    }
                    Ok(_) => toasts.danger("No peer configurations were returned".to_string()),
                    Err(message) => toasts.danger(message),
                },
                Err(api_error) => toasts.danger(api_error.message()),
            }
        });
    });

    let on_create_share = EventHandler::new(move |_: ()| {
        let Some(peer) = share_peer() else {
            return;
        };
        let api = api_share.clone();
        let configuration = config_share_url.clone();
        let mut share_busy = share_busy;
        let mut share_url = share_url;
        let mut error = error;
        let toasts = toasts;
        let platform = services_share.platform.clone();
        let days = share_days.read().parse::<i64>().unwrap_or(7).clamp(1, 365);
        let expire = (chrono::Utc::now() + chrono::Duration::days(days))
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();
        share_busy.set(true);
        spawn(async move {
            let payload = json!({
                "Configuration": configuration,
                "Peer": peer.id,
                "ExpireDate": expire,
            });
            match api.post(api::SHARE_CREATE, payload).await {
                Ok(envelope) => match api::envelope(envelope) {
                    Ok(data) => {
                        let share_id = data
                            .as_array()
                            .and_then(|items| items.first())
                            .and_then(|item| item.get("ShareID"))
                            .and_then(Value::as_str)
                            .map(str::to_string);
                        if let Some(id) = share_id {
                            let base = api.base_url().trim_end_matches('/').to_string();
                            let url = format!("{base}/share?ShareID={id}");
                            share_url.set(url.clone());
                            platform.copy_text(&url);
                            toasts.success("Share link copied to clipboard");
                        } else {
                            toasts.danger("The server did not return a share link");
                        }
                        share_busy.set(false);
                    }
                    Err(message) => {
                        share_busy.set(false);
                        toasts.danger(message.clone());
                        error.set(Some(message));
                    }
                },
                Err(api_error) => {
                    share_busy.set(false);
                    let message = api_error.message();
                    toasts.danger(message.clone());
                    error.set(Some(message));
                }
            }
        });
    });

    let platform_copy = services_share_platform;
    let copy_share = move |_| {
        let url = share_url();
        if !url.is_empty() {
            platform_copy.copy_text(&url);
            toasts.success("Share link copied to clipboard");
        }
    };

    let config_info = config_state();
    let all_peers = peers();
    let restricted_peers = restricted();
    let total_receive: f64 = all_peers.iter().map(|peer| peer_totals(peer).0).sum();
    let total_sent: f64 = all_peers.iter().map(|peer| peer_totals(peer).1).sum();
    let total_usage = total_receive + total_sent;
    let total_peers = all_peers.len() + restricted_peers.len();
    let online = all_peers.iter().filter(|peer| is_online(peer)).count();
    let port = config_info
        .as_ref()
        .map(|config| config.listen_port.clone())
        .unwrap_or_default();
    let protocol = config_info
        .as_ref()
        .map(|config| config.protocol.clone())
        .unwrap_or_else(|| "wg".to_string());
    let has_tor = config_info
        .as_ref()
        .map(|config| config.has_tor)
        .unwrap_or(false);
    let address = config_info
        .as_ref()
        .map(|config| config.address.clone())
        .unwrap_or_default();
    let public_key = config_info
        .as_ref()
        .map(|config| config.public_key.clone())
        .unwrap_or_default();
    let private_key = config_info
        .as_ref()
        .map(|config| config.private_key.clone())
        .unwrap_or_default();
    let config_name_display = config_info
        .as_ref()
        .map(|config| config.name.clone())
        .unwrap_or_else(|| configuration.clone());
    let running = config_info
        .as_ref()
        .map(|config| config.status)
        .unwrap_or(false);

    let tcp_route = tcp_routes()
        .into_iter()
        .find(|route| api::string_at(route, &["config_name"]) == config_name_display);
    let tcp_running = tcp_route
        .as_ref()
        .map(|route| api::bool_at(route, &["running"]))
        .unwrap_or(false);
    let tcp_port = tcp_route
        .as_ref()
        .map(|route| api::f64_at(route, &["tcp_port"]) as i64)
        .unwrap_or(443);
    let tcp_route_count = tcp_routes().len();
    let tcp_peers = all_peers
        .iter()
        .filter(|peer| peer.wgtcptunnel_enabled)
        .count();
    let cloudflare_route = cloudflare_routes()
        .into_iter()
        .find(|route| api::string_at(route, &["config_name"]) == config_name_display);
    let cloudflare_hostname = cloudflare_route
        .as_ref()
        .map(|route| api::string_at(route, &["hostname"]))
        .unwrap_or_default();

    let mut display_peers = all_peers
        .iter()
        .cloned()
        .map(|peer| (peer, false))
        .chain(restricted_peers.iter().cloned().map(|peer| (peer, true)))
        .collect::<Vec<_>>();
    let query = search_value().to_lowercase();
    if !query.is_empty() {
        display_peers.retain(|(peer, _)| {
            peer.name.to_lowercase().contains(&query)
                || peer.id.to_lowercase().contains(&query)
                || peer.allowed_ip.to_lowercase().contains(&query)
        });
    }
    let key = sort_key();
    display_peers.sort_by(|(left, left_restricted), (right, right_restricted)| {
        let ordering = match key.as_str() {
            "status" => is_online(left).cmp(&is_online(right)),
            "allowed_ip" => left.allowed_ip.cmp(&right.allowed_ip),
            "restricted" => left_restricted.cmp(right_restricted),
            _ => peer_label(left)
                .to_lowercase()
                .cmp(&peer_label(right).to_lowercase()),
        };
        ordering
    });
    let sort_label = match key.as_str() {
        "status" => i18n.tr("Status"),
        "allowed_ip" => i18n.tr("Allowed IPs"),
        "restricted" => i18n.tr("Restricted"),
        _ => i18n.tr("Name"),
    };
    let interval_label = match refresh_interval() {
        5000 => i18n.tr("5 Seconds"),
        10000 => i18n.tr("10 Seconds"),
        30000 => i18n.tr("30 Seconds"),
        60000 => i18n.tr("1 Minutes"),
        _ => i18n.tr("5 Seconds"),
    };

    let usage_series = vec![LineSeries::new(
        i18n.tr("Total Usage"),
        "#0d6efd",
        usage_history(),
    )];
    let received_series = vec![LineSeries::new(
        i18n.tr("Data Received"),
        "#0d6efd",
        received_history(),
    )];
    let sent_series = vec![LineSeries::new(
        i18n.tr("Data Sent"),
        "#198754",
        sent_history(),
    )];
    let latest_received = received_history().last().copied().unwrap_or(0.0);
    let latest_sent = sent_history().last().copied().unwrap_or(0.0);
    let switch_id = if private_key.is_empty() {
        format!("switch{config_name_display}")
    } else {
        format!("switch{private_key}")
    };

    rsx! {
        div { class: "mt-md-5 mt-3 text-body",
            div { class: "container-fluid",
                div { class: "d-flex align-items-sm-center flex-column flex-sm-row gap-3",
                    div {
                        div { class: "d-flex align-items-center gap-3",
                            h1 { class: "mb-0 display-4", samp { "{config_name_display}" } }
                        }
                        br {}
                        div { class: "text-muted d-flex align-items-center gap-2",
                            h5 { class: "mb-0",
                                ProtocolBadge { protocol: protocol.clone(), has_tor }
                            }
                        }
                    }
                    div { class: "ms-sm-auto d-flex gap-2 flex-column",
                        div { class: "card rounded-3 bg-transparent",
                            div { class: "card-body py-2 d-flex align-items-center",
                                small { class: "text-muted", {i18n.tr("Status")} }
                                div {
                                    class: if running { "dot ms-2 active" } else { "dot ms-2" }
                                }
                                div { class: "form-check form-switch mb-0 ms-auto pe-0 me-0",
                                    label {
                                        class: "form-check-label",
                                        style: "cursor: pointer;",
                                        r#for: "{switch_id}",
                                        if *config_toggling.read() {
                                            span {
                                                class: "spinner-border spinner-border-sm ms-2",
                                                aria_hidden: "true",
                                            }
                                        } else if running {
                                            {i18n.tr("On")}
                                        } else {
                                            {i18n.tr("Off")}
                                        }
                                    }
                                    input {
                                        class: "form-check-input",
                                        style: "cursor: pointer;",
                                        disabled: *config_toggling.read(),
                                        r#type: "checkbox",
                                        role: "switch",
                                        id: "{switch_id}",
                                        checked: running,
                                        onchange: move |_| on_toggle_config.call(()),
                                    }
                                }
                            }
                        }
                        Link {
                            to: Route::TcpTunnel {},
                            class: "card rounded-3 bg-transparent tls-pipe-card text-decoration-none",
                            title: "Click to manage TCP Tunnel",
                            div { class: "card-body py-2 d-flex align-items-center gap-2",
                                small { class: "text-muted d-flex align-items-center gap-1",
                                    i { class: "bi bi-ethernet" }
                                    {i18n.tr("TCP Tunnel")}
                                }
                                div {
                                    class: if tcp_running { "dot ms-2 active" } else { "dot ms-2" }
                                }
                                if tcp_running {
                                    small { class: "text-success",
                                        ":{tcp_port}"
                                        if tcp_route_count > 1 {
                                            span { class: "text-muted ms-1",
                                                "({tcp_route_count} configs)"
                                            }
                                        }
                                    }
                                } else if *loading.read() {
                                    small { class: "text-muted",
                                        span { class: "spinner-border spinner-border-sm", aria_hidden: "true" }
                                    }
                                } else {
                                    small { class: "text-muted", {i18n.tr("Off")} }
                                }
                                if tcp_peers > 0 {
                                    span { class: "badge bg-info-subtle text-info-emphasis ms-auto",
                                        style: "font-size: 0.7rem;",
                                        "{tcp_peers} "
                                        {i18n.tr("peer")}
                                        if tcp_peers > 1 {
                                            "s"
                                        }
                                    }
                                }
                                i { class: "bi bi-gear-fill text-muted ms-2", style: "font-size: 0.8rem;" }
                            }
                        }
                        Link {
                            to: Route::TcpTunnel {},
                            class: "card rounded-3 bg-transparent tls-pipe-card mt-2 text-decoration-none",
                            title: "Click to manage Cloudflare Tunnel",
                            div { class: "card-body py-2 d-flex align-items-center gap-2",
                                small { class: "text-muted d-flex align-items-center gap-1",
                                    i { class: "bi bi-cloud-fill" }
                                    {i18n.tr("Cloudflare Tunnel")}
                                }
                                if !cloudflare_hostname.is_empty() {
                                    small { class: "text-success",
                                        i { class: "bi bi-check-circle me-1" }
                                        "{cloudflare_hostname}"
                                    }
                                } else if *loading.read() {
                                    small { class: "text-muted",
                                        span { class: "spinner-border spinner-border-sm", aria_hidden: "true" }
                                    }
                                } else {
                                    small { class: "text-muted", {i18n.tr("Off")} }
                                }
                                i { class: "bi bi-gear-fill text-muted ms-auto", style: "font-size: 0.8rem;" }
                            }
                        }
                        div { class: "d-flex gap-2 flex-wrap",
                            button {
                                class: "titleBtn py-2 text-decoration-none btn text-primary-emphasis bg-primary-subtle rounded-3 border-1 border-primary-subtle",
                                r#type: "button",
                                onclick: move |_| on_open_add.call(()),
                                i { class: "bi bi-plus-circle me-2" }
                                {i18n.tr("Peer")}
                            }
                            button {
                                class: "titleBtn py-2 text-decoration-none btn text-primary-emphasis bg-primary-subtle rounded-3 border-1 border-primary-subtle",
                                r#type: "button",
                                onclick: move |_| on_open_config.call(()),
                                i { class: "bi bi-gear-fill me-2" }
                                {i18n.tr("Configuration Settings")}
                            }
                        }
                    }
                }
                hr {}

                div { class: "row mt-3 gy-2 gx-2 mb-2",
                    div { class: "col-12 col-lg-3",
                        div { class: "card rounded-3 bg-transparent h-100",
                            div { class: "card-body py-2 d-flex flex-column justify-content-center",
                                p { class: "mb-0 text-muted", small { {i18n.tr("Address")} } }
                                "{address}"
                            }
                        }
                    }
                    div { class: "col-12 col-lg-3",
                        div { class: "card rounded-3 bg-transparent h-100",
                            div { class: "card-body py-2 d-flex flex-column justify-content-center",
                                p { class: "mb-0 text-muted", small { {i18n.tr("Listen Port")} } }
                                "{port}"
                            }
                        }
                    }
                    div { class: "col-12 col-lg-6", style: "word-break: break-all",
                        div { class: "card rounded-3 bg-transparent h-100",
                            div { class: "card-body py-2 d-flex flex-column justify-content-center",
                                p { class: "mb-0 text-muted", small { {i18n.tr("Public Key")} } }
                                samp { "{public_key}" }
                            }
                        }
                    }
                }

                div { class: "row gx-2 gy-2 mb-2",
                    div { class: "col-12 col-lg-3",
                        div { class: "card rounded-3 bg-transparent h-100",
                            div { class: "card-body d-flex",
                                div {
                                    p { class: "mb-0 text-muted", small { {i18n.tr("Connected Peers")} } }
                                    strong { class: "h4", "{online} / {total_peers}" }
                                }
                                i { class: "bi bi-ethernet ms-auto h2 text-muted" }
                            }
                        }
                    }
                    div { class: "col-12 col-lg-3",
                        div { class: "card rounded-3 bg-transparent h-100",
                            div { class: "card-body d-flex",
                                div {
                                    p { class: "mb-0 text-muted", small { {i18n.tr("Total Usage")} } }
                                    strong { class: "h4", "{gb(total_usage)} GB" }
                                }
                                i { class: "bi bi-arrow-down-up ms-auto h2 text-muted" }
                            }
                        }
                    }
                    div { class: "col-12 col-lg-3",
                        div { class: "card rounded-3 bg-transparent h-100",
                            div { class: "card-body d-flex",
                                div {
                                    p { class: "mb-0 text-muted", small { {i18n.tr("Total Received")} } }
                                    strong { class: "h4 text-primary", "{gb(total_receive)} GB" }
                                }
                                i { class: "bi bi-arrow-down ms-auto h2 text-muted" }
                            }
                        }
                    }
                    div { class: "col-12 col-lg-3",
                        div { class: "card rounded-3 bg-transparent h-100",
                            div { class: "card-body d-flex",
                                div {
                                    p { class: "mb-0 text-muted", small { {i18n.tr("Total Sent")} } }
                                    strong { class: "h4 text-success", "{gb(total_sent)} GB" }
                                }
                                i { class: "bi bi-arrow-up ms-auto h2 text-muted" }
                            }
                        }
                    }
                }

                div { class: "row gx-2 gy-2 mb-3",
                    div { class: "col-12",
                        div { class: "card rounded-3 bg-transparent", style: "height: 270px;",
                            div { class: "card-header bg-transparent border-0",
                                small { class: "text-muted", {i18n.tr("Peers Data Usage")} }
                            }
                            div { class: "card-body pt-1", style: "height: 200px;",
                                SvgLineChart {
                                    series: usage_series,
                                    height: 175,
                                    legend: true,
                                    unit: "GB".to_string(),
                                }
                            }
                        }
                    }
                    div { class: "col-sm col-lg-6",
                        div { class: "card rounded-3 bg-transparent", style: "height: 270px;",
                            div { class: "card-header bg-transparent border-0 d-flex align-items-center",
                                small { class: "text-muted", {i18n.tr("Real Time Received Data Usage")} }
                                if !received_history().is_empty() {
                                    small { class: "text-primary fw-bold ms-auto",
                                        "{latest_received:.2} Mb/s"
                                    }
                                }
                            }
                            div { class: "card-body pt-1", style: "height: 200px;",
                                SvgLineChart {
                                    series: received_series,
                                    height: 175,
                                    legend: false,
                                    unit: "Mb/s".to_string(),
                                }
                            }
                        }
                    }
                    div { class: "col-sm col-lg-6",
                        div { class: "card rounded-3 bg-transparent", style: "height: 270px;",
                            div { class: "card-header bg-transparent border-0 d-flex align-items-center",
                                small { class: "text-muted", {i18n.tr("Real Time Sent Data Usage")} }
                                if !sent_history().is_empty() {
                                    small { class: "text-success fw-bold ms-auto",
                                        "{latest_sent:.2} Mb/s"
                                    }
                                }
                            }
                            div { class: "card-body pt-1", style: "height: 200px;",
                                SvgLineChart {
                                    series: sent_series,
                                    height: 175,
                                    legend: false,
                                    unit: "Mb/s".to_string(),
                                }
                            }
                        }
                    }
                }

                hr {}

                div { style: "margin-bottom: 80px;",
                    if !all_peers.is_empty() || !restricted_peers.is_empty() {
                        div { class: "d-flex flex-column gap-2 my-4",
                            div { class: "d-flex gap-2 peerSearchContainer",
                                div { class: "dropdown",
                                    button {
                                        class: "btn w-100 btn-sm text-primary-emphasis bg-primary-subtle rounded-3 border-1 border-primary-subtle position-relative",
                                        r#type: "button",
                                        aria_expanded: sort_open(),
                                        onclick: move |_| sort_open.set(!sort_open()),
                                        i { class: "bi bi-sort-up me-2" }
                                        {i18n.tr("Sort By")}
                                        span { class: "badge text-bg-primary ms-2", "{sort_label}" }
                                    }
                                    if sort_open() {
                                        ul { class: "dropdown-menu rounded-3 show",
                                            for (value , label) in [
                                                ("status", i18n.tr("Status")),
                                                ("name", i18n.tr("Name")),
                                                ("allowed_ip", i18n.tr("Allowed IPs")),
                                                ("restricted", i18n.tr("Restricted")),
                                            ] {
                                                li { key: "{value}",
                                                    button {
                                                        class: "dropdown-item d-flex align-items-center",
                                                        r#type: "button",
                                                        onclick: move |_| {
                                                            sort_key.set(value.to_string());
                                                            sort_open.set(false);
                                                        },
                                                        small { "{label}" }
                                                        small { class: "ms-auto",
                                                            if sort_key() == value {
                                                                i { class: "bi bi-check-circle-fill" }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                div { class: "dropdown",
                                    button {
                                        class: "btn btn-sm w-100 text-primary-emphasis bg-primary-subtle rounded-3 border-1 border-primary-subtle position-relative",
                                        r#type: "button",
                                        aria_expanded: interval_open(),
                                        onclick: move |_| interval_open.set(!interval_open()),
                                        i { class: "bi bi-arrow-repeat me-2" }
                                        {i18n.tr("Refresh Interval")}
                                        span { class: "badge text-bg-primary ms-2", "{interval_label}" }
                                    }
                                    if interval_open() {
                                        ul { class: "dropdown-menu rounded-3 show",
                                            for (value , label) in [
                                                (5000_u64, i18n.tr("5 Seconds")),
                                                (10000, i18n.tr("10 Seconds")),
                                                (30000, i18n.tr("30 Seconds")),
                                                (60000, i18n.tr("1 Minutes")),
                                            ] {
                                                li { key: "{value}",
                                                    button {
                                                        class: "dropdown-item d-flex align-items-center",
                                                        r#type: "button",
                                                        onclick: move |_| {
                                                            refresh_interval.set(value);
                                                            interval_open.set(false);
                                                        },
                                                        small { "{label}" }
                                                        small { class: "ms-auto",
                                                            if refresh_interval() == value {
                                                                i { class: "bi bi-check-circle-fill" }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                button {
                                    class: "btn btn-sm text-primary-emphasis bg-primary-subtle rounded-3 border-1 border-primary-subtle ms-lg-auto",
                                    r#type: "button",
                                    onclick: move |_| search_open.set(true),
                                    i { class: "bi bi-search me-2" }
                                    {i18n.tr("Search")}
                                }
                                button {
                                    class: "btn btn-sm text-primary-emphasis bg-primary-subtle rounded-3 border-1 border-primary-subtle",
                                    r#type: "button",
                                    onclick: move |_| on_download_all.call(()),
                                    i { class: "bi bi-download me-2" }
                                    {i18n.tr("Download All")}
                                }
                                button {
                                    class: "btn btn-sm text-primary-emphasis bg-primary-subtle rounded-3 border-1 border-primary-subtle",
                                    r#type: "button",
                                    disabled: true,
                                    title: "Scheduled jobs are not available in this build",
                                    i { class: "bi bi-person-walking me-2" }
                                    {i18n.tr("Active Jobs")}
                                }
                            }
                        }
                    }

                    if let Some(message) = error() {
                        div { class: "alert alert-danger d-flex align-items-center gap-2 rounded-3",
                            i { class: "bi bi-exclamation-triangle" }
                            span { "{message}" }
                            button {
                                r#type: "button",
                                class: "btn-close ms-auto",
                                aria_label: "Close",
                                onclick: move |_| error.set(None),
                            }
                        }
                    }

                    if *loading.read() {
                        Spinner { label: i18n.tr("Loading peers…") }
                    } else if display_peers.is_empty() {
                        p { class: "text-muted",
                            {i18n.tr("No peers yet. Add a peer to generate a WireGuard configuration.")}
                        }
                    } else {
                        div { class: "row gx-2 gy-2 z-0 position-relative",
                            for (peer , restricted) in display_peers.iter().cloned() {
                                div { key: "{peer.id}", class: "col-12 col-lg-6 col-xl-4",
                                    PeerCard {
                                        peer: peer.clone(),
                                        restricted,
                                        has_tcp_tunnel: peer.wgtcptunnel_enabled && tcp_route.is_some(),
                                        busy: action_busy() == Some(peer.id.clone()),
                                        on_edit,
                                        on_view,
                                        on_download: on_download_peer,
                                        on_share,
                                        on_restrict,
                                        on_allow,
                                        on_delete: on_delete_request,
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if search_open() {
                div { class: "fixed-bottom w-100 bottom-0", style: "z-index: 1001;",
                    div { class: "container-fluid",
                        div { class: "row g-0",
                            div { class: "col-md-3 col-lg-2" }
                            div { class: "col-md-9 col-lg-10 d-flex justify-content-center py-2",
                                div { class: "rounded-3 p-2 border shadow bg-body-tertiary w-100",
                                    div { class: "d-flex gap-1 align-items-center px-2",
                                        h6 { class: "mb-0 me-2",
                                            label { r#for: "searchPeers",
                                                i { class: "bi bi-search" }
                                            }
                                        }
                                        input {
                                            class: "form-control rounded-3 bg-secondary-subtle border-1 border-secondary-subtle",
                                            id: "searchPeers",
                                            placeholder: i18n.tr("Search Peers..."),
                                            value: "{search_value}",
                                            oninput: move |event| search_value.set(event.value()),
                                        }
                                        button {
                                            class: "btn btn-secondary rounded-3 d-flex align-items-center",
                                            r#type: "button",
                                            onclick: move |_| search_open.set(false),
                                            i { class: "bi bi-x-circle-fill me-2" }
                                            {i18n.tr("Hide")}
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        Modal {
            title: i18n.tr("Configuration Settings"),
            open: config_edit_open,
            div { class: "d-flex flex-column gap-3",
                div { class: "d-flex align-items-center gap-3",
                    small { class: "text-muted", {i18n.tr("Name")} }
                    small { "{config_name_display}" }
                }
                hr { class: "my-0" }
                div { class: "d-flex align-items-center gap-3",
                    small { class: "text-muted", style: "word-break: keep-all;",
                        {i18n.tr("Public Key")}
                    }
                    small { class: "ms-auto", style: "word-break: break-all;", "{public_key}" }
                }
                hr { class: "my-0" }
                TextField {
                    label: i18n.tr("Private Key"),
                    value: config_edit_private_key,
                    monospace: true,
                }
                TextField {
                    label: i18n.tr("IP Address/CIDR"),
                    value: config_edit_address,
                    monospace: true,
                }
                TextField {
                    label: i18n.tr("Listen Port"),
                    value: config_edit_port,
                    kind: "number".to_string(),
                }
                TextArea { label: "PreUp".to_string(), value: config_edit_pre_up, rows: 2 }
                TextArea { label: "PostUp".to_string(), value: config_edit_post_up, rows: 2 }
                TextArea { label: "PreDown".to_string(), value: config_edit_pre_down, rows: 2 }
                TextArea { label: "PostDown".to_string(), value: config_edit_post_down, rows: 2 }
                div { class: "d-flex align-items-center gap-2 mt-2",
                    Link {
                        class: "btn bg-warning-subtle border-warning-subtle text-warning-emphasis rounded-3",
                        to: Route::RestoreConfiguration {},
                        i { class: "bi bi-copy me-2" }
                        {i18n.tr("Backup & Restore")}
                    }
                    button {
                        class: "btn bg-secondary-subtle border-secondary-subtle text-secondary-emphasis rounded-3 ms-auto",
                        r#type: "button",
                        onclick: move |_| config_edit_open.set(false),
                        {i18n.tr("Cancel")}
                    }
                    button {
                        class: "btn bg-primary-subtle border-primary-subtle text-primary-emphasis rounded-3",
                        r#type: "button",
                        disabled: *config_edit_busy.read(),
                        onclick: move |_| on_save_config.call(()),
                        i { class: "bi bi-save-fill me-2" }
                        if *config_edit_busy.read() {
                            {i18n.tr("Saving...")}
                        } else {
                            {i18n.tr("Save")}
                        }
                    }
                }
            }
        }

        Modal {
            title: i18n.tr("Add peer"),
            subtitle: i18n.tr("Generate keys and assign an available address"),
            open: add_open,
            div { class: "stack",
                div { class: "segmented",
                    button {
                        class: if !*add_bulk.read() { "segment active" } else { "segment" },
                        onclick: move |_| add_bulk.set(false),
                        "{i18n.tr(\"Single peer\")}"
                    }
                    button {
                        class: if *add_bulk.read() { "segment active" } else { "segment" },
                        onclick: move |_| add_bulk.set(true),
                        "{i18n.tr(\"Bulk add\")}"
                    }
                }
                if *add_bulk.read() {
                    TextField {
                        label: i18n.tr("How many peers?"),
                        value: add_bulk_amount,
                        kind: "number".to_string(),
                        required: true,
                    }
                } else {
                    TextField {
                        label: i18n.tr("Peer name"),
                        value: add_name,
                        placeholder: i18n.tr("Laptop, phone, office…"),
                    }
                    label { class: "field",
                        span { class: "field-label", {i18n.tr("Allowed IPs")} }
                        input {
                            class: "input mono",
                            value: "{add_ip}",
                            oninput: move |event| add_ip.set(event.value()),
                            placeholder: "10.8.0.2/32",
                        }
                        small { class: "field-hint",
                            "{available_ips.read().len()} {i18n.tr(\"addresses available\")}"
                        }
                    }
                }
                div { class: "form-grid",
                    TextField { label: "DNS", value: add_dns, monospace: true }
                    TextField { label: i18n.tr("Endpoint allowed IPs"), value: add_endpoint_allowed, monospace: true }
                    TextField { label: "MTU", value: add_mtu, kind: "number".to_string() }
                    TextField { label: i18n.tr("Persistent keepalive"), value: add_keepalive, kind: "number".to_string() }
                }
                Toggle { label: i18n.tr("Generate preshared key"), checked: add_psk }
                Toggle { label: i18n.tr("Enable TCP tunnel"), checked: add_tunnel }
                div { class: "modal-actions",
                    button {
                        class: "btn btn-secondary",
                        onclick: move |_| add_open.set(false),
                        "{i18n.tr(\"Cancel\")}"
                    }
                    button {
                        class: "btn btn-primary",
                        disabled: *add_busy.read(),
                        onclick: move |_| on_add.call(()),
                        if *add_busy.read() {
                            span { class: "spinner spinner-sm" }
                            "{i18n.tr(\"Adding…\")}"
                        } else {
                            Icon { name: "plus".to_string(), size: 16 }
                            "{i18n.tr(\"Add peer\")}"
                        }
                    }
                }
            }
        }

        Modal {
            title: i18n.tr("Edit peer"),
            open: edit_open,
            div { class: "stack",
                TextField { label: i18n.tr("Name"), value: edit_name }
                TextField { label: i18n.tr("Allowed IPs"), value: edit_ip, monospace: true }
                div { class: "form-grid",
                    TextField { label: "DNS", value: edit_dns, monospace: true }
                    TextField { label: i18n.tr("Endpoint allowed IPs"), value: edit_endpoint_allowed, monospace: true }
                    TextField { label: "MTU", value: edit_mtu, kind: "number".to_string() }
                    TextField { label: i18n.tr("Persistent keepalive"), value: edit_keepalive, kind: "number".to_string() }
                }
                details { class: "advanced-block",
                    summary { "{i18n.tr(\"Keys and advanced\")}" }
                    div { class: "stack",
                        TextArea { label: i18n.tr("Private key"), value: edit_private_key, rows: 2 }
                        TextArea { label: i18n.tr("Preshared key"), value: edit_psk, rows: 2 }
                    }
                }
                Toggle { label: i18n.tr("Enable TCP tunnel"), checked: edit_tunnel }
                div { class: "modal-actions",
                    button {
                        class: "btn btn-secondary",
                        onclick: move |_| edit_open.set(false),
                        "{i18n.tr(\"Cancel\")}"
                    }
                    button {
                        class: "btn btn-primary",
                        disabled: *edit_busy.read(),
                        onclick: move |_| on_save_edit.call(()),
                        if *edit_busy.read() {
                            span { class: "spinner spinner-sm" }
                            "{i18n.tr(\"Saving…\")}"
                        } else {
                            "{i18n.tr(\"Save changes\")}"
                        }
                    }
                }
            }
        }

        Modal {
            title: i18n.tr("Peer configuration"),
            open: view_open,
            if let Some((name, file_name, contents)) = viewing() {
                div { class: "stack",
                    p { class: "muted", "{name}" }
                    div { class: "qr-center",
                        QrCodeImage { text: contents.clone(), size: 240 }
                    }
                    div { class: "share-actions",
                        button {
                            class: "btn btn-primary",
                            onclick: {
                                let file_name = file_name.clone();
                                let contents = contents.clone();
                                let platform = services_download.platform.clone();
                                move |_| platform.download_bytes(
                                    &format!("{file_name}.conf"),
                                    contents.as_bytes(),
                                    "text/plain",
                                )
                            },
                            Icon { name: "download".to_string(), size: 16 }
                            "{i18n.tr(\"Download .conf\")}"
                        }
                        button {
                            class: "btn btn-secondary",
                            onclick: {
                                let contents = contents.clone();
                                let platform = services_download.platform.clone();
                                move |_| {
                                    platform.copy_text(&contents);
                                }
                            },
                            Icon { name: "copy".to_string(), size: 16 }
                            "{i18n.tr(\"Copy configuration\")}"
                        }
                    }
                    details { class: "advanced-block",
                        summary { "{i18n.tr(\"Show raw configuration\")}" }
                        pre { class: "code-block", "{contents}" }
                    }
                }
            }
        }

        Modal {
            title: i18n.tr("Share peer"),
            open: share_open,
            div { class: "stack",
                p { class: "muted",
                    "{i18n.tr(\"Anyone with this link can download the peer configuration until it expires.\")}"
                }
                TextField {
                    label: i18n.tr("Link expires in (days)"),
                    value: share_days,
                    kind: "number".to_string(),
                }
                if !share_url.read().is_empty() {
                    div { class: "share-link",
                        input { class: "input mono", readonly: true, value: "{share_url}" }
                        button { class: "btn btn-secondary", onclick: copy_share,
                            Icon { name: "copy".to_string(), size: 16 }
                        }
                    }
                }
                div { class: "modal-actions",
                    button {
                        class: "btn btn-secondary",
                        onclick: move |_| share_open.set(false),
                        "{i18n.tr(\"Close\")}"
                    }
                    button {
                        class: "btn btn-primary",
                        disabled: *share_busy.read(),
                        onclick: move |_| on_create_share.call(()),
                        if *share_busy.read() {
                            span { class: "spinner spinner-sm" }
                            "{i18n.tr(\"Creating…\")}"
                        } else if share_url.read().is_empty() {
                            Icon { name: "link".to_string(), size: 16 }
                            "{i18n.tr(\"Create link\")}"
                        } else {
                            Icon { name: "refresh".to_string(), size: 16 }
                            "{i18n.tr(\"Regenerate\")}"
                        }
                    }
                }
            }
        }

        ConfirmDialog {
            title: i18n.tr("Delete peer"),
            message: match delete_target() {
                Some(peer) => format!(
                    "{} {}? {}",
                    i18n.tr("Delete"),
                    peer_label(&peer),
                    i18n.tr("The key and its traffic history will be removed permanently.")
                ),
                None => i18n.tr("Delete this peer?"),
            },
            open: delete_open,
            busy: *delete_busy.read(),
            confirm_label: i18n.tr("Delete"),
            onconfirm: on_delete_confirm,
        }
    }
}

fn format_rate_limit(value: i64, unit: &str) -> String {
    if value <= 0 {
        return "∞".to_string();
    }
    match unit {
        "Gb" => format!("{:.2}Gb/s", value as f64 / (1024.0 * 1024.0)),
        "Kb" => format!("{value}Kb/s"),
        _ => format!("{:.2}Mb/s", value as f64 / 1024.0),
    }
}

#[component]
fn PeerCard(
    peer: PeerDto,
    restricted: bool,
    has_tcp_tunnel: bool,
    busy: bool,
    on_edit: EventHandler<PeerDto>,
    on_view: EventHandler<PeerDto>,
    on_download: EventHandler<PeerDto>,
    on_share: EventHandler<PeerDto>,
    on_restrict: EventHandler<PeerDto>,
    on_allow: EventHandler<PeerDto>,
    on_delete: EventHandler<PeerDto>,
) -> Element {
    let i18n = use_i18n();
    let online = is_online(&peer);
    let label = if peer.name.trim().is_empty() {
        i18n.tr("Untitled Peer")
    } else {
        peer.name.clone()
    };
    let handshake = if peer.latest_handshake.is_empty() || peer.latest_handshake == "N/A" {
        i18n.tr("No Handshake")
    } else {
        friendly_date(&peer.latest_handshake)
    };
    let mut menu_open = use_signal(|| false);
    let mut rate_unit = use_signal(|| "Mb".to_string());
    let unit = rate_unit.read().clone();
    let download_rate = format_rate_limit(peer.download_rate_limit, &unit);
    let upload_rate = format_rate_limit(peer.upload_rate_limit, &unit);
    let received = peer.cumu_receive + peer.total_receive;
    let sent = peer.cumu_sent + peer.total_sent;

    let toggle_rate_unit = move |_| {
        let next = match rate_unit.read().as_str() {
            "Mb" => "Gb",
            "Gb" => "Kb",
            _ => "Mb",
        };
        rate_unit.set(next.to_string());
    };

    rsx! {
        div {
            class: if restricted {
                "card shadow-sm rounded-3 peerCard bg-transparent border-warning"
            } else {
                "card shadow-sm rounded-3 peerCard bg-transparent"
            },
            div {
                if restricted {
                    div { class: "border-0 card-header bg-transparent text-warning fw-bold",
                        style: "font-size: 0.8rem",
                        i { class: "bi bi-lock-fill me-2" }
                        {i18n.tr("Access Restricted")}
                    }
                } else {
                    div { class: "card-header bg-transparent d-flex align-items-center gap-2 border-0",
                        div { class: if online { "dot ms-0 active" } else { "dot ms-0" } }
                        div { class: "ms-auto d-flex gap-2", style: "font-size: 0.8rem",
                            span { class: "text-primary",
                                i { class: "bi bi-arrow-down" }
                                strong { "{received:.4}" }
                                " GB"
                                small { class: "text-muted ms-1",
                                    "({download_rate}\u{00a0}"
                                    i {
                                        class: "bi bi-arrow-repeat",
                                        role: "button",
                                        onclick: toggle_rate_unit,
                                    }
                                    ")"
                                }
                            }
                            span { class: "text-success",
                                i { class: "bi bi-arrow-up" }
                                strong { "{sent:.4}" }
                                " GB"
                                small { class: "text-muted ms-1",
                                    "({upload_rate}\u{00a0}"
                                    i {
                                        class: "bi bi-arrow-repeat",
                                        role: "button",
                                        onclick: toggle_rate_unit,
                                    }
                                    ")"
                                }
                            }
                            if handshake != i18n.tr("No Handshake") {
                                span { class: "text-secondary",
                                    i { class: "bi bi-arrows-angle-contract" }
                                    " {handshake} {i18n.tr(\"ago\")}"
                                }
                            }
                        }
                    }
                }
            }
            div { class: "card-body pt-1", style: "font-size: 0.9rem",
                h6 { class: "d-flex align-items-center gap-2",
                    span { "{label}" }
                    if has_tcp_tunnel {
                        span {
                            class: "badge bg-info-subtle text-info-emphasis",
                            style: "font-size: 0.65rem;",
                            title: i18n.tr("TCP Tunnel Enabled"),
                            i { class: "bi bi-ethernet me-1" }
                            {i18n.tr("TCP")}
                        }
                    }
                }
                div { class: "mb-1",
                    small { class: "text-muted", {i18n.tr("Public Key")} }
                    small { class: "d-block",
                        samp { class: "peer-key", "{peer.id}" }
                    }
                }
                div {
                    small { class: "text-muted", {i18n.tr("Allowed IPs")} }
                    small { class: "d-block",
                        samp { class: "peer-allowed-ip", "{peer.allowed_ip}" }
                    }
                }
                div { class: "d-flex align-items-end",
                    div {
                        class: if *menu_open.read() {
                            "ms-auto px-2 rounded-3 subMenuBtn position-relative active"
                        } else {
                            "ms-auto px-2 rounded-3 subMenuBtn position-relative"
                        },
                        a {
                            role: "button",
                            class: "text-body",
                            onclick: move |_| menu_open.set(!menu_open()),
                            h5 { class: "mb-0",
                                i { class: "bi bi-three-dots" }
                            }
                        }
                        if *menu_open.read() {
                            ul {
                                class: "dropdown-menu mt-2 shadow-lg d-block rounded-3",
                                style: "max-width: 200px; min-width: 200px; right: 1rem; position: absolute; z-index: 1001;",
                                if restricted {
                                    li {
                                        a {
                                            class: "dropdown-item d-flex text-warning",
                                            role: "button",
                                            onclick: {
                                                let peer = peer.clone();
                                                move |_| {
                                                    menu_open.set(false);
                                                    on_allow.call(peer.clone());
                                                }
                                            },
                                            i { class: "me-auto bi bi-unlock" }
                                            {i18n.tr("Allow Access")}
                                        }
                                    }
                                } else {
                                    if !peer.private_key.is_empty() {
                                        li {
                                            div { class: "d-flex",
                                                style: "padding-left: var(--bs-dropdown-item-padding-x); padding-right: var(--bs-dropdown-item-padding-x);",
                                                PeerToolButton {
                                                    icon: "download",
                                                    title: i18n.tr("Download"),
                                                    onclick: {
                                                        let peer = peer.clone();
                                                        move |_| {
                                                            menu_open.set(false);
                                                            on_download.call(peer.clone());
                                                        }
                                                    },
                                                }
                                                PeerToolButton {
                                                    icon: "qr-code",
                                                    title: i18n.tr("QR Code"),
                                                    onclick: {
                                                        let peer = peer.clone();
                                                        move |_| {
                                                            menu_open.set(false);
                                                            on_view.call(peer.clone());
                                                        }
                                                    },
                                                }
                                                PeerToolButton {
                                                    icon: "body-text",
                                                    title: i18n.tr("Configuration File"),
                                                    onclick: {
                                                        let peer = peer.clone();
                                                        move |_| {
                                                            menu_open.set(false);
                                                            on_view.call(peer.clone());
                                                        }
                                                    },
                                                }
                                                PeerToolButton {
                                                    icon: "share",
                                                    title: i18n.tr("Share"),
                                                    onclick: {
                                                        let peer = peer.clone();
                                                        move |_| {
                                                            menu_open.set(false);
                                                            on_share.call(peer.clone());
                                                        }
                                                    },
                                                }
                                            }
                                        }
                                    } else {
                                        li {
                                            small {
                                                class: "w-100 dropdown-item text-muted",
                                                style: "white-space: break-spaces; font-size: 0.7rem",
                                                {i18n.tr("Download & QR Code is not available due to no private key set for this peer")}
                                            }
                                        }
                                    }
                                    li { hr { class: "dropdown-divider" } }
                                    li {
                                        a {
                                            class: "dropdown-item d-flex",
                                            role: "button",
                                            onclick: {
                                                let peer = peer.clone();
                                                move |_| {
                                                    menu_open.set(false);
                                                    on_edit.call(peer.clone());
                                                }
                                            },
                                            i { class: "me-auto bi bi-pen" }
                                            {i18n.tr("Peer Settings")}
                                        }
                                    }
                                    li { hr { class: "dropdown-divider" } }
                                    li {
                                        a {
                                            class: if busy { "dropdown-item d-flex text-warning disabled" } else { "dropdown-item d-flex text-warning" },
                                            role: "button",
                                            onclick: {
                                                let peer = peer.clone();
                                                move |_| {
                                                    menu_open.set(false);
                                                    on_restrict.call(peer.clone());
                                                }
                                            },
                                            i { class: "me-auto bi bi-lock" }
                                            {i18n.tr("Restrict Access")}
                                        }
                                    }
                                    li {
                                        a {
                                            class: if busy { "dropdown-item d-flex fw-bold text-danger disabled" } else { "dropdown-item d-flex fw-bold text-danger" },
                                            role: "button",
                                            onclick: {
                                                let peer = peer.clone();
                                                move |_| {
                                                    menu_open.set(false);
                                                    on_delete.call(peer.clone());
                                                }
                                            },
                                            i { class: "me-auto bi bi-trash" }
                                            {i18n.tr("Delete")}
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn PeerToolButton(icon: &'static str, title: String, onclick: EventHandler<()>) -> Element {
    let mut hovered = use_signal(|| false);
    rsx! {
        a {
            class: "dropdown-item text-center px-0 rounded-3 position-relative",
            role: "button",
            onmouseenter: move |_| hovered.set(true),
            onmouseleave: move |_| hovered.set(false),
            onclick: move |_| onclick.call(()),
            i { class: "me-auto bi bi-{icon}" }
            if *hovered.read() {
                span {
                    class: "position-absolute d-block p-1 px-2 bg-body text-body rounded-3 border shadow",
                    style: "top: -34px; left: 0;",
                    small { "{title}" }
                }
            }
        }
    }
}
