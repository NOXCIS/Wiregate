// Shared Tor pluggable-transport constants for the dashboard UI.
//
// These mirror the canonical backend list in
// Src/wiregate/modules/Tor/constants.py (TOR_PLUGINS / BRIDGEDB_URLS). Keeping
// the values in one frontend module avoids the plugin names and the
// "which transports support BridgeDB" rule being duplicated across components.

// Pluggable transports the dashboard exposes in the UI.
export const TOR_PLUGINS = ['obfs4', 'webtunnel', 'snowflake'];

// Default transport selected when none is reported by the server.
export const DEFAULT_TOR_PLUGIN = 'obfs4';

// Transports whose bridges are fetched from BridgeDB. snowflake is intentionally
// excluded: it ships with static bridge lines rather than a BridgeDB transport.
export const BRIDGEDB_PLUGINS = ['obfs4', 'webtunnel'];

// True when `plugin` fetches its bridges from BridgeDB.
export const supportsBridgeDB = (plugin) => BRIDGEDB_PLUGINS.includes(plugin);
