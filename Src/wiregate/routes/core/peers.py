"""
Peer Management and Share Link endpoints.

Extracted from core_api.py: lines 748-1257.
"""
import logging
from datetime import datetime
from typing import Dict, Any

from fastapi import APIRouter, Query, Depends

from ...models.responses import StandardResponse
from ...models.requests import PeerBulkAction
from ...modules.Core import Configurations, DashboardConfig
from ...modules.Utilities import (
    GenerateWireguardPublicKey, GenerateWireguardPrivateKey,
    convert_response_object_to_dict
)
from ...modules.Share.ShareLink import AllPeerShareLinks
from ...modules.Security.fastapi_dependencies import require_authentication, get_async_db
from ._error_handler import handle_errors

logger = logging.getLogger('wiregate')

router = APIRouter()


# ============================================================================
# Peer Management Endpoints
# ============================================================================

@router.post('/addPeers/{configName}', response_model=StandardResponse)
@handle_errors("Add peers failed")
async def add_peers(
    configName: str,
    peer_data: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication),
    async_db = Depends(get_async_db)
):
    """Add peers to a configuration"""
    if configName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Configuration does not exist"
        )
    
    bulkAdd: bool = peer_data.get("bulkAdd", False)
    bulkAddAmount: int = peer_data.get('bulkAddAmount', 0)
    preshared_key_bulkAdd: bool = peer_data.get('preshared_key_bulkAdd', False)
    
    public_key: str = peer_data.get('public_key', "")
    allowed_ips: list = peer_data.get('allowed_ips', "")
    
    endpoint_allowed_ip: str = peer_data.get(
        'endpoint_allowed_ip',
        DashboardConfig.GetConfig("Peers", "peer_endpoint_allowed_ip")[1]
    )
    dns_addresses: str = peer_data.get(
        'DNS',
        DashboardConfig.GetConfig("Peers", "peer_global_DNS")[1]
    )
    mtu: int = peer_data.get('mtu', int(DashboardConfig.GetConfig("Peers", "peer_MTU")[1]))
    keep_alive: int = peer_data.get('keepalive', int(DashboardConfig.GetConfig("Peers", "peer_keep_alive")[1]))
    preshared_key: str = peer_data.get('preshared_key', "")
    
    if type(mtu) is not int or mtu < 0 or mtu > 1460:
        mtu = int(DashboardConfig.GetConfig("Peers", "peer_MTU")[1])
    if type(keep_alive) is not int or keep_alive < 0:
        keep_alive = int(DashboardConfig.GetConfig("Peers", "peer_keep_alive")[1])
    if len(dns_addresses) == 0:
        dns_addresses = DashboardConfig.GetConfig("Peers", "peer_global_DNS")[1]
    if len(endpoint_allowed_ip) == 0:
        endpoint_allowed_ip = DashboardConfig.GetConfig("Peers", "peer_endpoint_allowed_ip")[1]
    
    config = Configurations.get(configName)
    if not bulkAdd and (len(public_key) == 0 or len(allowed_ips) == 0):
        return StandardResponse(
            status=False,
            message="Please provide at least public_key and allowed_ips"
        )
    
    if not config.getStatus():
        toggle_success, toggle_msg = config.toggleConfiguration()
        if not toggle_success:
            return StandardResponse(
                status=False,
                message=f"Failed to start configuration: {toggle_msg}"
            )
    
    availableIps = await config.getAvailableIP()
    
    if bulkAdd:
        if type(preshared_key_bulkAdd) is not bool:
            preshared_key_bulkAdd = False
        
        if type(bulkAddAmount) is not int or bulkAddAmount < 1:
            return StandardResponse(
                status=False,
                message="Please specify amount of peers you want to add"
            )
        if not availableIps[0]:
            return StandardResponse(
                status=False,
                message="No more available IP can assign"
            )
        if bulkAddAmount > len(availableIps[1]):
            return StandardResponse(
                status=False,
                message=f"The maximum number of peers can add is {len(availableIps[1])}"
            )
        
        keyPairs = []
        for i in range(bulkAddAmount):
            # Generate private key
            private_success, newPrivateKey = GenerateWireguardPrivateKey()
            if not private_success or not newPrivateKey:
                return StandardResponse(
                    status=False,
                    message=f"Failed to generate private key for peer {i+1}"
                )
            
            # Generate public key from private key
            public_success, newPublicKey = GenerateWireguardPublicKey(newPrivateKey)
            if not public_success or not newPublicKey:
                return StandardResponse(
                    status=False,
                    message=f"Failed to generate public key for peer {i+1}"
                )
            
            # Generate preshared key if needed
            preshared_key = ""
            if preshared_key_bulkAdd:
                psk_success, psk_key = GenerateWireguardPrivateKey()
                if psk_success and psk_key:
                    preshared_key = psk_key
            
            keyPairs.append({
                "private_key": newPrivateKey,
                "id": newPublicKey,
                "preshared_key": preshared_key,
                "allowed_ip": availableIps[1][i],
                "name": f"BulkPeer #{(i + 1)}_{datetime.now().strftime('%Y%m%d_%H%M%S')}",
                "DNS": dns_addresses,
                "endpoint_allowed_ip": endpoint_allowed_ip,
                "mtu": mtu,
                "keepalive": keep_alive,
                "wgtcptunnel_enabled": peer_data.get('wgtcptunnel_enabled', False)
            })
        
        if len(keyPairs) == 0:
            return StandardResponse(
                status=False,
                message="Generating key pairs by bulk failed"
            )
        
        logger.debug(f"API: Calling addPeersAsync with {len(keyPairs)} bulk peers")
        result = await config.addPeersAsync(keyPairs)
        logger.debug(f"API: addPeersAsync result: {result}")
        if not result:
            return StandardResponse(
                status=False,
                message="Failed to add bulk peers"
            )
        return StandardResponse(status=True, message=f"Successfully added {len(keyPairs)} peers")
    else:
        if config.searchPeer(public_key)[0] is True:
            return StandardResponse(
                status=False,
                message=f"This peer already exist"
            )
        
        name = peer_data.get("name", "")
        private_key = peer_data.get("private_key", "")
        
        # Validate peer name uniqueness
        if name:
            existing_peers = await config.getPeersList()
            for existing_peer in existing_peers:
                if existing_peer.name == name:
                    return StandardResponse(
                        status=False,
                        message=f"A peer with the name '{name}' already exists in this configuration"
                    )
        
        for i in allowed_ips:
            if i not in availableIps[1]:
                return StandardResponse(
                    status=False,
                    message=f"This IP is not available: {i}"
                )
        
        logger.debug(f"API: Calling addPeersAsync with single peer: {public_key[:8]}...")
        status = await config.addPeersAsync([{
            "name": name,
            "id": public_key,
            "private_key": private_key,
            "allowed_ip": ','.join(allowed_ips),
            "preshared_key": preshared_key,
            "endpoint_allowed_ip": endpoint_allowed_ip,
            "DNS": dns_addresses,
            "mtu": mtu,
            "keepalive": keep_alive,
            "wgtcptunnel_enabled": peer_data.get('wgtcptunnel_enabled', False)
        }])
        if not status:
            return StandardResponse(
                status=False,
                message="Failed to add peer"
            )
        return StandardResponse(status=True, message="Peer added successfully")


@router.post('/updatePeerSettings/{configName}', response_model=StandardResponse)
async def update_peer_settings(
    configName: str,
    peer_update: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Update peer settings"""
    peer_id = peer_update.get('id')
    
    if not peer_id or configName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Configuration/Peer does not exist"
        )
    
    wireguardConfig = Configurations[configName]
    foundPeer, peer = wireguardConfig.searchPeer(peer_id)
    
    if foundPeer:
        # Use current values if not provided in update
        result = await peer.updatePeerAsync(
            peer_update.get('name') if peer_update.get('name') is not None else peer.name,
            peer_update.get('private_key') if peer_update.get('private_key') is not None else "",
            peer_update.get('preshared_key') if peer_update.get('preshared_key') is not None else "",
            peer_update.get('DNS') if peer_update.get('DNS') is not None else peer.DNS,
            peer_update.get('allowed_ip') if peer_update.get('allowed_ip') is not None else peer.allowed_ip,
            peer_update.get('endpoint_allowed_ip') if peer_update.get('endpoint_allowed_ip') is not None else peer.endpoint_allowed_ip,
            peer_update.get('mtu') if peer_update.get('mtu') is not None else peer.mtu,
            peer_update.get('keepalive') if peer_update.get('keepalive') is not None else peer.keepalive,
            peer_update.get('I1'),
            peer_update.get('I2'),
            peer_update.get('I3'),
            peer_update.get('I4'),
            peer_update.get('I5'),
            peer_update.get('wgtcptunnel_enabled') if 'wgtcptunnel_enabled' in peer_update else None
        )
        result_dict = convert_response_object_to_dict(result)
        return StandardResponse(**result_dict)
    
    return StandardResponse(status=False, message="Peer does not exist")


@router.post('/resetPeerData/{configName}', response_model=StandardResponse)
async def reset_peer_data(
    configName: str,
    reset_data: Dict[str, str],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Reset peer data usage"""
    peer_id = reset_data.get('id')
    reset_type = reset_data.get('type')
    
    if not peer_id or configName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Configuration/Peer does not exist"
        )
    
    wgc = Configurations.get(configName)
    foundPeer, peer = wgc.searchPeer(peer_id)
    
    if not foundPeer:
        return StandardResponse(
            status=False,
            message="Configuration/Peer does not exist"
        )
    
    # resetDataUsage calls async database method, need to await it
    # Default to "total" if type not provided
    if not reset_type:
        reset_type = "total"
    result = await wgc.db.reset_peer_data_usage(peer_id, reset_type)
    return StandardResponse(status=result)


@router.post('/deletePeers/{configName}', response_model=StandardResponse)
async def delete_peers(
    configName: str,
    delete_data: PeerBulkAction,
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Delete multiple peers from a configuration"""
    if configName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Configuration does not exist"
        )
    
    if len(delete_data.peers) == 0:
        return StandardResponse(
            status=False,
            message="Please specify one or more peers"
        )
    
    configuration = Configurations.get(configName)
    result = await configuration.deletePeersAsync(delete_data.peers)
    result_dict = convert_response_object_to_dict(result)
    return StandardResponse(**result_dict)


@router.post('/restrictPeers/{configName}', response_model=StandardResponse)
async def restrict_peers(
    configName: str,
    restrict_data: PeerBulkAction,
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Restrict multiple peers"""
    if configName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Configuration does not exist"
        )
    
    if len(restrict_data.peers) == 0:
        return StandardResponse(
            status=False,
            message="Please specify one or more peers"
        )
    
    configuration = Configurations.get(configName)
    result = await configuration.restrictPeersAsync(restrict_data.peers)
    result_dict = convert_response_object_to_dict(result)
    return StandardResponse(**result_dict)


@router.post('/allowAccessPeers/{configName}', response_model=StandardResponse)
@handle_errors("allowAccessPeers error")
async def allow_access_peers(
    configName: str,
    allow_data: PeerBulkAction,
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Allow access to restricted peers"""
    if configName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Configuration does not exist"
        )
    
    if len(allow_data.peers) == 0:
        return StandardResponse(
            status=False,
            message="Please specify one or more peers"
        )
    
    configuration = Configurations.get(configName)
    result = await configuration.allowAccessPeersAsync(allow_data.peers)
    result_dict = convert_response_object_to_dict(result)
    return StandardResponse(**result_dict)


@router.get("/downloadPeer/{configName}", response_model=StandardResponse)
async def download_peer(
    configName: str,
    id: str = Query(..., description="Peer ID"),
    tls_allow_self_signed: bool = Query(None, description="Allow self-signed certificates for TLS verification"),
    tls_skip_verification: bool = Query(None, description="Skip TLS certificate verification (insecure)"),
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Download peer configuration with optional TLS verification settings"""
    if configName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Configuration does not exist"
        )
    
    configuration = Configurations[configName]
    peerFound, peer = configuration.searchPeer(id)
    
    if not id or not peerFound:
        return StandardResponse(
            status=False,
            message="Peer does not exist"
        )
    
    # Pass TLS verification options to downloadPeer
    return StandardResponse(
        status=True,
        data=peer.downloadPeer(
            tls_allow_self_signed=tls_allow_self_signed,
            tls_skip_verification=tls_skip_verification
        )
    )


@router.get("/downloadAllPeers/{configName}", response_model=StandardResponse)
async def download_all_peers(
    configName: str,
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Download all peers configuration"""
    if configName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Configuration does not exist"
        )
    
    configuration = Configurations[configName]
    peerData = []
    untitledPeer = 0
    
    for i in configuration.Peers:
        file = i.downloadPeer()
        if file["fileName"] == "UntitledPeer_" + configName:
            file["fileName"] = str(untitledPeer) + "_" + file["fileName"]
            untitledPeer += 1
        peerData.append(file)
    
    return StandardResponse(status=True, data=peerData)


@router.get("/getAvailableIPs/{configName}", response_model=StandardResponse)
async def get_available_ips(
    configName: str,
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get available IPs for a configuration"""
    if configName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Configuration does not exist"
        )
    
    status, ips = await Configurations.get(configName).getAvailableIP()
    return StandardResponse(status=status, data=ips)


# ============================================================================
# Share Link Management
# ============================================================================

@router.post('/sharePeer/create', response_model=StandardResponse)
async def share_peer_create(
    share_data: Dict[str, str],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Create a peer share link"""
    Configuration = share_data.get('Configuration')
    Peer = share_data.get('Peer')
    ExpireDate = share_data.get('ExpireDate')
    
    if Configuration is None or Peer is None:
        return StandardResponse(
            status=False,
            message="Please specify configuration and peers"
        )
    
    activeLink = await AllPeerShareLinks.getLink(Configuration, Peer)
    if len(activeLink) > 0:
        return StandardResponse(
            status=True,
            message="This peer is already sharing. Please view data for shared link.",
            data=activeLink[0].toJson()
        )
    
    status, message = await AllPeerShareLinks.addLink(Configuration, Peer, ExpireDate)
    if not status:
        return StandardResponse(status=status, message=message)
    
    links = await AllPeerShareLinks.getLinkByID(message)
    return StandardResponse(status=True, data=[link.toJson() for link in links])


@router.post('/sharePeer/update', response_model=StandardResponse)
async def share_peer_update(
    update_data: Dict[str, str],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Update a peer share link"""
    ShareID: str = update_data.get("ShareID")
    ExpireDate: str = update_data.get("ExpireDate")
    
    if ShareID is None:
        return StandardResponse(
            status=False,
            message="Please specify ShareID"
        )
    
    if len(await AllPeerShareLinks.getLinkByID(ShareID)) == 0:
        return StandardResponse(
            status=False,
            message="ShareID does not exist"
        )
    
    status, message = await AllPeerShareLinks.updateLinkExpireDate(ShareID, ExpireDate)
    if not status:
        return StandardResponse(status=status, message=message)
    
    links = await AllPeerShareLinks.getLinkByID(ShareID)
    return StandardResponse(status=True, data=[link.toJson() for link in links])


@router.get('/sharePeer/get', response_model=StandardResponse)
async def share_peer_get(
    ShareID: str = Query(..., description="Share ID")
):
    """Get shared peer configuration (public endpoint)"""
    if not ShareID:
        return StandardResponse(
            status=False,
            message="Please provide ShareID"
        )
    
    link = await AllPeerShareLinks.getLinkByID(ShareID)
    if len(link) == 0:
        return StandardResponse(
            status=False,
            message="This link is either expired or invalid"
        )
    
    l = link[0]
    if l.Configuration not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="The peer you're looking for does not exist"
        )
    
    c = Configurations.get(l.Configuration)
    fp, p = c.searchPeer(l.Peer)
    
    if not fp:
        return StandardResponse(
            status=False,
            message="The peer you're looking for does not exist"
        )
    
    return StandardResponse(status=True, data=p.downloadPeer())
