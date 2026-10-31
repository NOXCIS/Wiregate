// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! LDAP bind and directory lookup used by `/authenticate`.

use ldap3::{LdapConnAsync, Scope, SearchEntry};
use serde_json::{json, Value};

use crate::dashboard_config::DashboardConfig;

#[derive(Debug, Clone)]
pub struct LdapUser {
    pub username: String,
    pub email: String,
    pub firstname: String,
    pub lastname: String,
}

impl LdapUser {
    pub fn to_json(&self) -> Value {
        json!({
            "username": self.username,
            "email": self.email,
            "firstname": self.firstname,
            "lastname": self.lastname,
        })
    }
}

fn escape_filter(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '\\' => escaped.push_str("\\5c"),
            '*' => escaped.push_str("\\2a"),
            '(' => escaped.push_str("\\28"),
            ')' => escaped.push_str("\\29"),
            '\0' => escaped.push_str("\\00"),
            _ => escaped.push(character),
        }
    }
    escaped
}

fn attribute(entry: &SearchEntry, name: &str, fallback: &str) -> String {
    entry
        .attrs
        .get(name)
        .and_then(|values| values.first())
        .cloned()
        .unwrap_or_else(|| fallback.to_string())
}

pub async fn authenticate_ldap(
    config: &DashboardConfig,
    username: &str,
    password: &str,
) -> Result<LdapUser, String> {
    if !config.get_bool("LDAP", "enabled") {
        return Err("LDAP authentication not enabled".into());
    }
    let server = config.get_string("LDAP", "server");
    if server.trim().is_empty() {
        return Err("LDAP Error: server is not configured".into());
    }
    let port = config
        .get_string("LDAP", "port")
        .parse::<u16>()
        .map_err(|_| "LDAP Error: Source port must be an integer".to_string())?;
    let use_ssl = config.get_bool("LDAP", "use_ssl");
    let url = format!(
        "{}://{}:{}",
        if use_ssl { "ldaps" } else { "ldap" },
        server,
        port
    );
    let (connection, mut ldap) = LdapConnAsync::new(&url)
        .await
        .map_err(|error| format!("LDAP Error: {error}"))?;
    ldap3::drive!(connection);

    let bind_dn = config.get_string("LDAP", "bind_dn");
    let bind_password = config.get_string("LDAP", "bind_password");
    if !bind_dn.is_empty() && !bind_password.is_empty() {
        ldap.simple_bind(&bind_dn, &bind_password)
            .await
            .map_err(|error| format!("LDAP Error: {error}"))?
            .success()
            .map_err(|error| format!("LDAP Error: {error}"))?;
    }

    let search_base = config.get_string("LDAP", "search_base");
    let search_filter = config
        .get_string("LDAP", "search_filter")
        .replace("%%s", "%s")
        .replace("%s", &escape_filter(username));
    let (entries, _result) = ldap
        .search(
            &search_base,
            Scope::Subtree,
            &search_filter,
            vec!["mail", "givenName", "sn"],
        )
        .await
        .map_err(|error| format!("LDAP Error: {error}"))?
        .success()
        .map_err(|error| format!("LDAP Error: {error}"))?;
    let Some(entry) = entries.first() else {
        let _ = ldap.unbind().await;
        return Err("User not found".into());
    };
    let entry = SearchEntry::construct(entry.clone());
    let user_dn = entry.dn.clone();

    if config.get_bool("LDAP", "require_group") {
        let group_dn = config.get_string("LDAP", "group_dn");
        let filter = format!("(&(objectClass=group)(member={}))", escape_filter(&user_dn));
        let (groups, _result) = ldap
            .search(&group_dn, Scope::Subtree, &filter, Vec::<String>::new())
            .await
            .map_err(|error| format!("LDAP Error: {error}"))?
            .success()
            .map_err(|error| format!("LDAP Error: {error}"))?;
        if groups.is_empty() {
            let _ = ldap.unbind().await;
            return Err("User not in required group".into());
        }
    }

    let (user_connection, mut user_ldap) = LdapConnAsync::new(&url)
        .await
        .map_err(|error| format!("LDAP Error: {error}"))?;
    ldap3::drive!(user_connection);
    let bind = user_ldap
        .simple_bind(&user_dn, password)
        .await
        .map_err(|error| format!("LDAP Error: {error}"))?;
    if bind.rc != 0 {
        let _ = user_ldap.unbind().await;
        let _ = ldap.unbind().await;
        return Err("Invalid credentials".into());
    }
    let _ = user_ldap.unbind().await;

    let result = LdapUser {
        username: username.to_string(),
        email: attribute(&entry, "mail", ""),
        firstname: attribute(&entry, "givenName", ""),
        lastname: attribute(&entry, "sn", ""),
    };
    let _ = ldap.unbind().await;
    Ok(result)
}
