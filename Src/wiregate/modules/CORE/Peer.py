"""WireGuard peer model and client config generation."""
import asyncio
import hashlib
import logging
import os
import re
import subprocess
import uuid
from typing import TYPE_CHECKING

from ..Config.DashboardConfig import DashboardConfig
from ..Utilities import (
    NormalizeCPSFormat,
    ValidateIPAddressesWithRange,
    ValidateDNSAddress,
    ValidateCPSFormat,
    GenerateWireguardPublicKey,
    ResponseObject,
)
from ..Security import (
    async_execute_wg_command,
    async_execute_wg_quick_command,
    async_execute_awg_command,
    async_execute_awg_quick_command,
)
from ..Share.ShareLink import AllPeerShareLinks
from ..Jobs import AllPeerJobs
from .CpsScramble import scramble_cps_pattern

if TYPE_CHECKING:
    from .Configuration import Configuration

logger = logging.getLogger('wiregate')

class Peer:
    def __init__(self, tableData, configuration: "Configuration"):
        self.configuration = configuration
        self.id = tableData.get("id", "")
        self.private_key = tableData.get("private_key", "")
        self.DNS = tableData.get("DNS", "")
        self.endpoint_allowed_ip = tableData.get("endpoint_allowed_ip", "")
        self.name = tableData.get("name", "")
        self.total_receive = tableData.get("total_receive", 0)
        self.total_sent = tableData.get("total_sent", 0)
        self.total_data = tableData.get("total_data", 0)
        self.endpoint = tableData.get("endpoint", "N/A")
        self.status = tableData.get("status", "stopped")
        self.latest_handshake = tableData.get("latest_handshake", "N/A")
        self.allowed_ip = tableData.get("allowed_ip", "N/A")
        self.cumu_receive = tableData.get("cumu_receive", 0)
        self.cumu_sent = tableData.get("cumu_sent", 0)
        self.cumu_data = tableData.get("cumu_data", 0)
        self.traffic = tableData.get("traffic", [])
        self.mtu = tableData.get("mtu", 1420)
        self.keepalive = tableData.get("keepalive", 21)
        self.remote_endpoint = tableData.get("remote_endpoint", "N/A")
        self.preshared_key = tableData.get("preshared_key", "")
        self.upload_rate_limit = tableData.get("upload_rate_limit", 0)
        self.download_rate_limit = tableData.get("download_rate_limit", 0)
        self.scheduler_type = tableData.get("scheduler_type", "htb")
        # Peer-specific I1-I5 CPS parameters (override config defaults if set)
        # Normalize raw hex values (0x...) to CPS tag format (<b 0x...>)
        self.I1 = NormalizeCPSFormat(tableData.get("I1", ""))
        self.I2 = NormalizeCPSFormat(tableData.get("I2", ""))
        self.I3 = NormalizeCPSFormat(tableData.get("I3", ""))
        self.I4 = NormalizeCPSFormat(tableData.get("I4", ""))
        self.I5 = NormalizeCPSFormat(tableData.get("I5", ""))
        # WgTcpTunnel per-peer setting (defaults to False)
        # Convert from database integer (0/1) or boolean to boolean
        wgtcptunnel_enabled = tableData.get("wgtcptunnel_enabled", False)
        if isinstance(wgtcptunnel_enabled, (int, str)):
            self.wgtcptunnel_enabled = bool(int(wgtcptunnel_enabled))
        else:
            self.wgtcptunnel_enabled = bool(wgtcptunnel_enabled)
    
        

    def _buildJson(self):
        self.getJobs()
        # Note: getShareLink should be called before toJson() in async contexts
        # If ShareLink is not set, it will be None in the JSON output
        # Create a copy of __dict__ without the configuration reference to avoid circular serialization
        peer_dict = self.__dict__.copy()
        peer_dict.pop('configuration', None)  # Remove circular reference
        
        # Convert jobs to serializable format
        if 'jobs' in peer_dict and peer_dict['jobs']:
            peer_dict['jobs'] = [job.toJson() for job in peer_dict['jobs']]
        
        # Convert ShareLink to serializable format
        if 'ShareLink' in peer_dict and peer_dict['ShareLink']:
            peer_dict['ShareLink'] = [link.toJson() for link in peer_dict['ShareLink']]
        
        return peer_dict

    async def toJson(self):
        return await asyncio.to_thread(self._buildJson)

    def __repr__(self):
        return str(self._buildJson())

    async def updatePeerAsync(self, name: str, private_key: str,
                   preshared_key: str,
                   dns_addresses: str, allowed_ip: str, endpoint_allowed_ip: str, mtu: int,
                   keepalive: int, i1: str = None, i2: str = None, i3: str = None, 
                   i4: str = None, i5: str = None, wgtcptunnel_enabled: bool = None) -> ResponseObject:
        """Async version of updatePeer"""
        if not self.configuration.getStatus():
            self.configuration.toggleConfiguration()
        cmd_prefix = self.configuration.get_iface_proto()
        peers_list = await self.configuration.getPeersList()
        existingAllowedIps = [item for row in list(
            map(lambda x: [q.strip() for q in x.split(',')],
                map(lambda y: y.allowed_ip,
                    list(filter(lambda k: k.id != self.id, peers_list))))) for item in row]

        if allowed_ip in existingAllowedIps:
            return ResponseObject(False, "Allowed IP already taken by another peer")
        if not ValidateIPAddressesWithRange(endpoint_allowed_ip):
            return ResponseObject(False, f"Endpoint Allowed IPs format is incorrect")
        if len(dns_addresses) > 0 and not ValidateDNSAddress(dns_addresses):
            return ResponseObject(False, f"DNS format is incorrect")
        if mtu < 0 or mtu > 1460:
            return ResponseObject(False, "MTU format is not correct")
        if keepalive < 0:
            return ResponseObject(False, "Persistent Keepalive format is not correct")
        
        # Validate I1-I5 CPS format if provided (only for AWG protocol)
        if cmd_prefix == "awg":
            i_params = [("I1", i1), ("I2", i2), ("I3", i3), ("I4", i4), ("I5", i5)]
            for param_name, param_value in i_params:
                if param_value is not None and param_value.strip():
                    is_valid, error_msg = ValidateCPSFormat(param_value.strip())
                    if not is_valid:
                        return ResponseObject(False, f"{param_name}: {error_msg}")
        
        if len(private_key) > 0:
            pubKey = GenerateWireguardPublicKey(private_key)
            if not pubKey[0] or pubKey[1] != self.id:
                return ResponseObject(False, "Private key does not match with the public key")
        try:
            # Use cryptographically secure random for UUID generation
            uid = str(uuid.uuid4())
            pskExist = len(preshared_key) > 0

            if pskExist:
                with open(uid, "w+") as f:
                    f.write(preshared_key)
            newAllowedIPs = allowed_ip.replace(" ", "")

            try:
                if cmd_prefix == "awg":
                    result = await async_execute_awg_command(
                        action='set',
                        interface=self.configuration.Name,
                        peer_key=self.id,
                        allowed_ips=newAllowedIPs,
                        preshared_key=preshared_key if pskExist else None
                    )
                else:
                    result = await async_execute_wg_command(
                        action='set',
                        interface=self.configuration.Name,
                        peer_key=self.id,
                        allowed_ips=newAllowedIPs,
                        preshared_key=preshared_key if pskExist else None
                    )
                if not result['success']:
                    return ResponseObject(False, f"Failed to update allowed IPs: {result.get('error', result.get('stderr', 'Unknown error'))}")
            finally:
                # Always clean up the temporary file
                if pskExist and os.path.exists(uid):
                    try:
                        os.remove(uid)
                    except OSError as e:
                        logger.warning(f"Failed to remove temporary file {uid}: {e}")
                    except Exception as e:
                        logger.warning(f"Unexpected error removing temporary file {uid}: {e}")

            if result['stderr'] and len(result['stderr'].strip()) != 0:
                return ResponseObject(False,
                                      "Update peer failed when updating Allowed IPs")
            
            if cmd_prefix == "awg":
                result = await async_execute_awg_quick_command('save', self.configuration.Name)
            else:
                result = await async_execute_wg_quick_command('save', self.configuration.Name)
            if not result['success']:
                return ResponseObject(False, f"Failed to save configuration: {result.get('error', result.get('stderr', 'Unknown error'))}")
            
            # Fix permissions after wg-quick save (it runs with sudo and creates files as root)
            self.configuration._fix_config_file_permissions()

            # Build update dict with peer fields
            update_data = {
                'name': name,
                'private_key': private_key,
                'DNS': dns_addresses,
                'endpoint_allowed_ip': endpoint_allowed_ip,
                'mtu': mtu,
                'keepalive': keepalive,
                'preshared_key': preshared_key
            }
            
            # Add wgtcptunnel_enabled if provided
            if wgtcptunnel_enabled is not None:
                update_data['wgtcptunnel_enabled'] = 1 if wgtcptunnel_enabled else 0
                # Update local attribute
                self.wgtcptunnel_enabled = bool(wgtcptunnel_enabled)
            
            # Add I1-I5 if provided (only for AWG protocol)
            # Normalize raw hex values (0x...) to CPS tag format (<b 0x...>)
            if self.configuration.get_iface_proto() == "awg":
                if i1 is not None:
                    update_data['I1'] = NormalizeCPSFormat(i1.strip() if i1 else "")
                if i2 is not None:
                    update_data['I2'] = NormalizeCPSFormat(i2.strip() if i2 else "")
                if i3 is not None:
                    update_data['I3'] = NormalizeCPSFormat(i3.strip() if i3 else "")
                if i4 is not None:
                    update_data['I4'] = NormalizeCPSFormat(i4.strip() if i4 else "")
                if i5 is not None:
                    update_data['I5'] = NormalizeCPSFormat(i5.strip() if i5 else "")
            
            await self.configuration.db.update_peer(self.id, update_data)
            
            # Update local attributes (normalize raw hex to CPS format)
            if i1 is not None:
                self.I1 = NormalizeCPSFormat(i1.strip() if i1 else "")
            if i2 is not None:
                self.I2 = NormalizeCPSFormat(i2.strip() if i2 else "")
            if i3 is not None:
                self.I3 = NormalizeCPSFormat(i3.strip() if i3 else "")
            if i4 is not None:
                self.I4 = NormalizeCPSFormat(i4.strip() if i4 else "")
            if i5 is not None:
                self.I5 = NormalizeCPSFormat(i5.strip() if i5 else "")
            
            return ResponseObject()
        except subprocess.CalledProcessError as exc:
            return ResponseObject(False, exc.output.decode("UTF-8").strip())

    def downloadPeer(self, tls_allow_self_signed: bool = None, tls_skip_verification: bool = None) -> dict[str, str]:
        filename = self.name
        if len(filename) == 0:
            filename = "UntitledPeer"
        filename = "".join(filename.split(' '))
        filename = f"{filename}_{self.configuration.Name}"
        illegal_filename = [".", ",", "/", "?", "<", ">", "\\", ":", "*", '|' '\"', "com1", "com2", "com3",
                            "com4", "com5", "com6", "com7", "com8", "com9", "lpt1", "lpt2", "lpt3", "lpt4",
                            "lpt5", "lpt6", "lpt7", "lpt8", "lpt9", "con", "nul", "prn"]
        for i in illegal_filename:
            filename = filename.replace(i, "")

        peerConfiguration = f'''[Interface]
PrivateKey = {self.private_key}
Address = {self.allowed_ip}
MTU = {str(self.mtu)}
'''
        if len(self.DNS) > 0:
            peerConfiguration += f"DNS = {self.DNS}\n"

        if self.configuration.get_iface_proto() == "awg":
            peerConfiguration += f'''
Jc = {self.configuration.Jc}
Jmin = {self.configuration.Jmin}
Jmax = {self.configuration.Jmax}
S1 = {self.configuration.S1}
S2 = {self.configuration.S2}
H1 = {self.configuration.H1}
H2 = {self.configuration.H2}
H3 = {self.configuration.H3}
H4 = {self.configuration.H4}
'''
            # Add I1-I5 if present (AmneziaWG 1.5)
            # Note: I1-I5 are one-way decoy packets sent before handshake initiation.
            # They do NOT need to match between peers/configs - each side configures
            # independently for its own outbound traffic. The receiver silently drops
            # these packets (expected behavior).
            # Use peer-specific I1-I5 if set, otherwise scramble from config base values
            seed = f"{self.configuration.Name}_{self.id}"
            
            # I1: Use peer-specific if set, otherwise scramble from config
            if self.I1 and self.I1.strip():
                peerConfiguration += f'I1 = {self.I1}\n'
            elif self.configuration.I1 and self.configuration.I1.strip():
                scrambled_i1 = scramble_cps_pattern(self.configuration.I1, seed + "_I1")
                peerConfiguration += f'I1 = {scrambled_i1}\n'
            
            # I2: Use peer-specific if set, otherwise scramble from config
            if self.I2 and self.I2.strip():
                peerConfiguration += f'I2 = {self.I2}\n'
            elif self.configuration.I2 and self.configuration.I2.strip():
                scrambled_i2 = scramble_cps_pattern(self.configuration.I2, seed + "_I2")
                peerConfiguration += f'I2 = {scrambled_i2}\n'
            
            # I3: Use peer-specific if set, otherwise scramble from config
            if self.I3 and self.I3.strip():
                peerConfiguration += f'I3 = {self.I3}\n'
            elif self.configuration.I3 and self.configuration.I3.strip():
                scrambled_i3 = scramble_cps_pattern(self.configuration.I3, seed + "_I3")
                peerConfiguration += f'I3 = {scrambled_i3}\n'
            
            # I4: Use peer-specific if set, otherwise scramble from config
            if self.I4 and self.I4.strip():
                peerConfiguration += f'I4 = {self.I4}\n'
            elif self.configuration.I4 and self.configuration.I4.strip():
                scrambled_i4 = scramble_cps_pattern(self.configuration.I4, seed + "_I4")
                peerConfiguration += f'I4 = {scrambled_i4}\n'
            
            # I5: Use peer-specific if set, otherwise scramble from config
            if self.I5 and self.I5.strip():
                peerConfiguration += f'I5 = {self.I5}\n'
            elif self.configuration.I5 and self.configuration.I5.strip():
                scrambled_i5 = scramble_cps_pattern(self.configuration.I5, seed + "_I5")
                peerConfiguration += f'I5 = {scrambled_i5}\n'

        peerConfiguration += f'''
[Peer]
PublicKey = {self.configuration.PublicKey}
AllowedIPs = {self.endpoint_allowed_ip}
Endpoint = {DashboardConfig.GetConfig("Peers", "remote_endpoint")[1]}:{self.configuration.ListenPort}
PersistentKeepalive = {str(self.keepalive)}
'''
        if len(self.preshared_key) > 0:
            peerConfiguration += f"PresharedKey = {self.preshared_key}\n"
        
        # Add WgTcpTunnel configuration if enabled for this peer AND configuration
        try:
            from ..Utilities.WgTcpTunnelManager import get_wgtcptunnel_manager
            manager = get_wgtcptunnel_manager()
            route = manager.get_route(self.configuration.Name)
            
            # Only add TCP tunnel parameters if:
            # 1. TCP tunnel is enabled for the configuration (route exists)
            # 2. TCP tunnel is enabled for this specific peer (wgtcptunnel_enabled is True)
            if route and getattr(self, 'wgtcptunnel_enabled', False):
                # WgTcpTunnel is enabled - add configuration to peer
                # Note: Endpoint above uses UDP port (ListenPort) for standard WireGuard.
                # When WgTcpTunnel is enabled, the client will use WgTcpTunnelTcpPort instead.
                peerConfiguration += f"WgTcpTunnel = true\n"
                peerConfiguration += f"WgTcpTunnelTcpPort = {route.tcp_port}\n"
                
                # Add target UDP port for routing mode
                # When connecting to a shared tunnel server (multiple configs on same TCP port),
                # the client must send a 2-byte UDP port identifier at connection start.
                peerConfiguration += f"WgTcpTunnelUdpPort = {route.wireguard_port}\n"
                
                # Cloudflare Zero Trust mapping (if the config is exposed via a
                # managed cloudflare tunnel). The relay script
                # (scripts/client/cloudflare-relay.sh) parses these keys to dial
                # the Cloudflare hostname natively (WSS) or via cloudflared.
                try:
                    from ..Utilities.CloudflareTunnelManager import get_cloudflare_manager
                    cf_manager = get_cloudflare_manager()
                    cf_route = cf_manager.get_route(self.configuration.Name)
                    if cf_route:
                        cf_hostname = cf_route.get('hostname')
                        if cf_hostname:
                            peerConfiguration += f"WgTcpTunnelCloudflareHostname = {cf_hostname}\n"
                            peerConfiguration += f"WgTcpTunnelCloudflarePort = 443\n"
                        # Service-token auth: the token ID is emitted so the
                        # relay/third-party tooling can reference the Access app.
                        # The matching SECRET is a client-side credential — the
                        # manager never stores it, so it can only reach the
                        # client via env (CF_SERVICE_TOKEN_SECRET); it is emitted
                        # here only if the route ever carries it (canonical key
                        # set parity with the relay script).
                        if cf_route.get('service_token_id'):
                            peerConfiguration += f"WgTcpTunnelCloudflareServiceTokenId = {cf_route['service_token_id']}\n"
                        if cf_route.get('service_token_secret'):
                            peerConfiguration += f"WgTcpTunnelCloudflareServiceTokenSecret = {cf_route['service_token_secret']}\n"
                except ImportError:
                    # CloudflareTunnelManager not available (older installs), skip
                    pass
                except Exception as e:
                    logger = logging.getLogger('wiregate')
                    logger.debug(f"Error adding Cloudflare tunnel config to peer: {e}")
                
                # Get server status to check for WebSocket, TLS, and other settings
                server = manager.get_server(self.configuration.Name)
                if server:
                    status = server.get_status()
                    if status.get('use_websocket', False):
                        peerConfiguration += f"WgTcpTunnelWebSocket = true\n"
                    
                    # Add TLS settings if enabled on server
                    if status.get('use_tls', False):
                        peerConfiguration += f"WgTcpTunnelTls = true\n"
                        # Configure TLS verification based on parameters or defaults
                        if tls_skip_verification is True:
                            # Skip verification (insecure, for testing only)
                            peerConfiguration += f"WgTcpTunnelTlsSkipVerification = true\n"
                        elif tls_allow_self_signed is True or (tls_allow_self_signed is None and tls_skip_verification is None):
                            # Allow self-signed by default for easier setup, or if explicitly requested
                            peerConfiguration += f"WgTcpTunnelTlsAllowSelfSigned = true\n"
                        # If tls_allow_self_signed is False and tls_skip_verification is False/None,
                        # use standard certificate verification (no additional config needed)
                    
                    # Add TCP/App keep-alive settings if configured
                    tcp_keepalive = status.get('tcp_keepalive')
                    if tcp_keepalive and tcp_keepalive > 0:
                        peerConfiguration += f"WgTcpTunnelTcpKeepAlive = {tcp_keepalive}\n"
                    
                    app_keepalive = status.get('app_keepalive')
                    if app_keepalive and app_keepalive > 0:
                        peerConfiguration += f"WgTcpTunnelAppKeepAlive = {app_keepalive}\n"
                
                # Add all timeout parameters with sensible defaults
                # These values can be overridden by the client if needed
                
                # ConnectTimeout: Time to wait for TCP connection establishment (seconds)
                peerConfiguration += f"WgTcpTunnelConnectTimeout = 10\n"
                
                # ReadTimeout: Time to wait for data on TCP socket (seconds)
                peerConfiguration += f"WgTcpTunnelReadTimeout = 30\n"
                
                # WriteTimeout: Time to wait for TCP write to complete (seconds)
                peerConfiguration += f"WgTcpTunnelWriteTimeout = 30\n"
                
                # HandshakeTimeout: Time to wait for WebSocket handshake (seconds)
                peerConfiguration += f"WgTcpTunnelHandshakeTimeout = 10\n"
                
                # HealthCheckInterval: Interval between connection health checks (seconds)
                peerConfiguration += f"WgTcpTunnelHealthCheckInterval = 60\n"
                
                # MaxQueueAge: Maximum age of queued packets before they're dropped (seconds)
                peerConfiguration += f"WgTcpTunnelMaxQueueAge = 5\n"
                
                # MaxReconnectDelay: Maximum delay between reconnection attempts (seconds)
                peerConfiguration += f"WgTcpTunnelMaxReconnectDelay = 60\n"
        except ImportError:
            # WgTcpTunnelManager not available, skip
            pass
        except Exception as e:
            # Log error but don't fail peer config generation
            logger = logging.getLogger('wiregate')
            logger.debug(f"Error adding WgTcpTunnel config to peer: {e}")
        
        return {
            "fileName": filename,
            "file": peerConfiguration
        }

    def getJobs(self, force_refresh=False):
        logger.debug(f" getJobs called for peer {self.id} in config {self.configuration.Name}")
        # Always read from AllPeerJobs — saveJob/deleteJob update that list in
        # place; a per-peer cache served stale job data after edits (see peer_jobs
        # hammer: updated Value not visible in getWireguardConfigurationInfo).
        self.jobs = AllPeerJobs.searchJob(self.configuration.Name, self.id)
        logger.debug(f" Found {len(self.jobs)} jobs for peer {self.id}")
        for i, job in enumerate(self.jobs):
            logger.debug(f"   Job {i+1}: {job.toJson()}")

    def refreshJobs(self):
        """Refresh jobs from the in-memory AllPeerJobs registry."""
        self.getJobs(force_refresh=True)

    async def getShareLink(self):
        self.ShareLink = await AllPeerShareLinks.getLink(self.configuration.Name, self.id)

    def resetDataUsage(self, type):
        try:
            return self.configuration.db.reset_peer_data_usage(self.id, type)
        except Exception:
            return False


