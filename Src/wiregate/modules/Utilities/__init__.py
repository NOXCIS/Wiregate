"""
Utilities package for WireGate.

Shared helpers, SSL configuration constants, WgTcpTunnel management, CPS
pattern tooling, and archive/snapshot utilities.
"""

from .Helpers import (
    strToBool,
    get_backup_paths,
    RegexMatch,
    StringToBoolean,
    ValidateIPAddressesWithRange,
    ValidateIPAddresses,
    ValidateDNSAddress,
    GenerateWireguardPublicKey,
    GenerateWireguardPrivateKey,
    NormalizeCPSFormat,
    ValidateCPSFormat,
    ResponseObject,
    convert_response_object_to_dict,
)

__all__ = [
    'strToBool',
    'get_backup_paths',
    'RegexMatch',
    'StringToBoolean',
    'ValidateIPAddressesWithRange',
    'ValidateIPAddresses',
    'ValidateDNSAddress',
    'GenerateWireguardPublicKey',
    'GenerateWireguardPrivateKey',
    'NormalizeCPSFormat',
    'ValidateCPSFormat',
    'ResponseObject',
    'convert_response_object_to_dict',
]
