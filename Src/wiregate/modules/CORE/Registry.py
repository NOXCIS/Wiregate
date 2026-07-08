"""Global in-memory WireGuard configuration registry."""
from __future__ import annotations

import threading
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from .Configuration import Configuration

Configurations: dict[str, Configuration] = {}

_config_names: set[str] = set()
_config_ports: set[str] = set()
_config_addresses: set[str] = set()
_registry_lock = threading.Lock()


def _index_values(config: Configuration) -> tuple[str, str, str]:
    return config.Name, str(config.ListenPort), config.Address


def try_register_configuration(
    name: str, port: str, address: str, config: Configuration
) -> tuple[bool, str, str]:
    """Atomically verify uniqueness and register a configuration."""
    port_str = str(port)
    with _registry_lock:
        if name in _config_names:
            return (
                False,
                f'Already have a configuration with the name "{name}"',
                "ConfigurationName",
            )
        if port_str in _config_ports:
            return (
                False,
                f'Already have a configuration with the port "{port}"',
                "ListenPort",
            )
        if address in _config_addresses:
            return (
                False,
                f'Already have a configuration with the address "{address}"',
                "Address",
            )
        Configurations[name] = config
        _config_names.add(name)
        if port_str:
            _config_ports.add(port_str)
        if address:
            _config_addresses.add(address)
    return True, "", ""


def register_configuration(name: str, config: Configuration) -> None:
    """Register a configuration and update duplicate-check indexes."""
    indexed_name, port, address = _index_values(config)
    with _registry_lock:
        Configurations[name] = config
        _config_names.add(indexed_name)
        if port:
            _config_ports.add(port)
        if address:
            _config_addresses.add(address)


def unregister_configuration(name: str) -> Configuration | None:
    """Remove a configuration and update duplicate-check indexes."""
    with _registry_lock:
        config = Configurations.pop(name, None)
        if config is None:
            return None
        indexed_name, port, address = _index_values(config)
        _config_names.discard(indexed_name)
        if port:
            _config_ports.discard(port)
        if address:
            _config_addresses.discard(address)
        return config


def check_configuration_duplicates(
    name: str, port: str, address: str
) -> tuple[bool, str, str]:
    """Return (is_duplicate, message, field_name) for O(1) duplicate checks."""
    port_str = str(port)
    with _registry_lock:
        if name in _config_names:
            return (
                True,
                f'Already have a configuration with the name "{name}"',
                "ConfigurationName",
            )
        if port_str in _config_ports:
            return (
                True,
                f'Already have a configuration with the port "{port}"',
                "ListenPort",
            )
        if address in _config_addresses:
            return (
                True,
                f'Already have a configuration with the address "{address}"',
                "Address",
            )
    return False, "", ""


def rebuild_configuration_indexes() -> None:
    """Rebuild duplicate-check indexes from the current registry."""
    with _registry_lock:
        _config_names.clear()
        _config_ports.clear()
        _config_addresses.clear()
        for config in list(Configurations.values()):
            indexed_name, port, address = _index_values(config)
            _config_names.add(indexed_name)
            if port:
                _config_ports.add(port)
            if address:
                _config_addresses.add(address)


def update_configuration_indexes(
    old_name: str,
    old_port: str,
    old_address: str,
    new_name: str,
    new_port: str,
    new_address: str,
) -> None:
    """Update indexes after port/address/name changes."""
    with _registry_lock:
        _config_names.discard(old_name)
        if old_port:
            _config_ports.discard(str(old_port))
        if old_address:
            _config_addresses.discard(old_address)
        _config_names.add(new_name)
        if new_port:
            _config_ports.add(str(new_port))
        if new_address:
            _config_addresses.add(new_address)
