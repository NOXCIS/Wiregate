"""
Tor integration package.

Splits the former monolithic tor_api.py logic into:

  * constants -- plugin names, BridgeDB URLs, control ports, log dir, snowflake
                 bridge lines.
  * service   -- config read/write/publish, plugin detection, process control,
                 status probing, log read/list/clear.
  * bridges   -- BridgeDB fetch and torrc bridge-line rewriting.

Route handlers in routes/tor_api.py delegate here and stay thin.
"""
from . import constants, service, bridges
from .service import TorError

__all__ = ['constants', 'service', 'bridges', 'TorError']
