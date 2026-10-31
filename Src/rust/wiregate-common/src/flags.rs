// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

// Minimal Go-style flag parser.
//
// Mirrors the subset of `flag` package semantics that our Go binaries rely on:
//   -flag            (bool: present => true)
//   -flag=value      (any kind)
//   -flag value      (non-bool kinds consume the next arg)
//   --flag ...       (identical to single-dash)
//   positional args follow after `--` or after the first non-flag token
//
// The parser is pre-registered: callers declare each flag up front so an
// unknown flag is a hard error (matches Go's flag.Parse) and a missing value
// for a non-bool flag is reported with the same wording used by the Go
// binaries so integration tests stay stable.

use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Bool,
    String,
}

pub struct FlagSet {
    kinds: HashMap<String, Kind>,
    bools: HashMap<String, bool>,
    strings: HashMap<String, String>,
    pub positional: Vec<String>,
}

impl Default for FlagSet {
    fn default() -> Self {
        Self::new()
    }
}

impl FlagSet {
    pub fn new() -> Self {
        Self {
            kinds: HashMap::new(),
            bools: HashMap::new(),
            strings: HashMap::new(),
            positional: Vec::new(),
        }
    }

    pub fn bool(&mut self, name: &str, default: bool) {
        self.kinds.insert(name.to_string(), Kind::Bool);
        self.bools.insert(name.to_string(), default);
    }

    pub fn string(&mut self, name: &str, default: &str) {
        self.kinds.insert(name.to_string(), Kind::String);
        self.strings.insert(name.to_string(), default.to_string());
    }

    pub fn get_bool(&self, name: &str) -> bool {
        *self.bools.get(name).unwrap_or(&false)
    }

    pub fn get_string(&self, name: &str) -> String {
        self.strings.get(name).cloned().unwrap_or_default()
    }

    pub fn parse<I: IntoIterator<Item = String>>(&mut self, args: I) -> Result<(), String> {
        let mut iter = args.into_iter().peekable();
        while let Some(raw) = iter.next() {
            if raw == "--" {
                self.positional.extend(iter);
                return Ok(());
            }
            if !raw.starts_with('-') || raw == "-" {
                self.positional.push(raw);
                self.positional.extend(iter);
                return Ok(());
            }

            let stripped = raw
                .strip_prefix("--")
                .or_else(|| raw.strip_prefix('-'))
                .unwrap_or(&raw);

            let (name, inline_val) = match stripped.split_once('=') {
                Some((n, v)) => (n.to_string(), Some(v.to_string())),
                None => (stripped.to_string(), None),
            };

            let kind = *self
                .kinds
                .get(&name)
                .ok_or_else(|| format!("flag provided but not defined: -{name}"))?;

            match kind {
                Kind::Bool => match inline_val.as_deref() {
                    None => {
                        self.bools.insert(name, true);
                    }
                    Some("true" | "1" | "t" | "T") => {
                        self.bools.insert(name, true);
                    }
                    Some("false" | "0" | "f" | "F") => {
                        self.bools.insert(name, false);
                    }
                    Some(other) => {
                        return Err(format!(
                            "invalid boolean value \"{other}\" for -{name}: parse error"
                        ));
                    }
                },
                Kind::String => {
                    let value = match inline_val {
                        Some(v) => v,
                        None => iter
                            .next()
                            .ok_or_else(|| format!("flag needs an argument: -{name}"))?,
                    };
                    self.strings.insert(name, value);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn bool_flag_sets_true() {
        let mut fs = FlagSet::new();
        fs.bool("json", false);
        fs.parse(args(&["-json"])).unwrap();
        assert!(fs.get_bool("json"));
    }

    #[test]
    fn bool_double_dash_same_as_single() {
        let mut fs = FlagSet::new();
        fs.bool("json", false);
        fs.parse(args(&["--json"])).unwrap();
        assert!(fs.get_bool("json"));
    }

    #[test]
    fn string_flag_with_space() {
        let mut fs = FlagSet::new();
        fs.string("action", "");
        fs.parse(args(&["-action", "start"])).unwrap();
        assert_eq!(fs.get_string("action"), "start");
    }

    #[test]
    fn string_flag_with_equals() {
        let mut fs = FlagSet::new();
        fs.string("action", "");
        fs.parse(args(&["-action=start"])).unwrap();
        assert_eq!(fs.get_string("action"), "start");
    }

    #[test]
    fn unknown_flag_is_error() {
        let mut fs = FlagSet::new();
        let err = fs.parse(args(&["-nope"])).unwrap_err();
        assert!(err.contains("not defined"));
    }

    #[test]
    fn missing_value_is_error() {
        let mut fs = FlagSet::new();
        fs.string("action", "");
        let err = fs.parse(args(&["-action"])).unwrap_err();
        assert!(err.contains("needs an argument"));
    }
}
