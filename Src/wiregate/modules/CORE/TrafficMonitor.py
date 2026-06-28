"""WireGuard/AmneziaWG traffic rate monitoring.

Sync subprocess calls (wg/awg show transfer). Async route callers must wrap
calculate_rate / get_transfer_data in asyncio.to_thread (see data_charts_api).
"""
import logging
import time

from ..Security import execute_wg_command, execute_awg_command

logger = logging.getLogger('wiregate')

class WireGuardTrafficMonitor:
    """Accurate traffic monitor using native WireGuard/AmneziaWG statistics with per-peer granularity"""
    
    def __init__(self):
        # Track per-peer statistics: {interface_name: {peer_public_key: {'recv': bytes, 'sent': bytes, 'timestamp': time}}}
        self.last_measurement = {}
    
    def get_transfer_data(self, interface_name, protocol='wg'):
        """Get cumulative transfer data from wg/awg show transfer command"""
        try:
            # Use appropriate command based on protocol
            cmd_func = execute_awg_command if protocol == 'awg' else execute_wg_command
            result = cmd_func('show', interface_name, subcommand='transfer')
            
            if not result['success']:
                logger.debug(f"Failed to get transfer data for {interface_name}: {result.get('error', 'Unknown error')}")
                return None
                
            # Parse output: peer_key\tsent\treceived
            lines = result['stdout'].strip().split('\n')
            peer_data = {}
            total_recv = 0
            total_sent = 0
            
            for line in lines:
                if not line.strip():
                    continue
                    
                parts = line.split('\t')
                if len(parts) == 3:
                    peer_key = parts[0]
                    sent_bytes = int(parts[1])
                    recv_bytes = int(parts[2])
                    
                    peer_data[peer_key] = {
                        'recv': recv_bytes,
                        'sent': sent_bytes,
                        'timestamp': time.time()
                    }
                    
                    total_recv += recv_bytes
                    total_sent += sent_bytes
            
            # Return both per-peer data and interface totals
            return {
                'peer_data': peer_data,
                'total_recv': total_recv,
                'total_sent': total_sent,
                'timestamp': time.time()
            }
                
        except Exception as e:
            logger.debug(f"Could not get transfer data for {interface_name}: {str(e)}")
            return None
    
    def calculate_rate(self, interface_name, protocol='wg'):
        """Calculate real-time transfer rate in Mbps using per-peer aggregation"""
        current_data = self.get_transfer_data(interface_name, protocol)
        
        if not current_data:
            return {"sent": 0, "recv": 0, "sample_period": 0}
        
        # Check if we have previous measurements
        if interface_name in self.last_measurement:
            last_data = self.last_measurement[interface_name]
            time_diff = current_data['timestamp'] - last_data['timestamp']
            
            if time_diff > 0:
                # Calculate deltas for total interface traffic
                recv_diff = current_data['total_recv'] - last_data['total_recv']
                sent_diff = current_data['total_sent'] - last_data['total_sent']
                
                # Handle counter resets (interface restart)
                if recv_diff < 0:
                    recv_diff = current_data['total_recv']
                if sent_diff < 0:
                    sent_diff = current_data['total_sent']
                
                # Convert to Mbps
                recv_rate_mbps = (recv_diff * 8) / (time_diff * 1_000_000)
                sent_rate_mbps = (sent_diff * 8) / (time_diff * 1_000_000)
                
                # Store current measurement for next calculation
                self.last_measurement[interface_name] = current_data
                
                return {
                    "sent": round(sent_rate_mbps, 3),
                    "recv": round(recv_rate_mbps, 3),
                    "sample_period": round(time_diff, 3)
                }
        
        # First measurement, store and return 0
        self.last_measurement[interface_name] = current_data
        return {"sent": 0, "recv": 0, "sample_period": 0}

    def get_peer_rates(self, interface_name, protocol='wg'):
        """Get per-peer transfer rates for detailed analysis"""
        current_data = self.get_transfer_data(interface_name, protocol)
        
        if not current_data or interface_name not in self.last_measurement:
            return {}
        
        last_data = self.last_measurement[interface_name]
        time_diff = current_data['timestamp'] - last_data['timestamp']
        
        if time_diff <= 0:
            return {}
        
        peer_rates = {}
        
        # Calculate rate for each peer
        for peer_key, current_peer in current_data['peer_data'].items():
            if peer_key in last_data['peer_data']:
                last_peer = last_data['peer_data'][peer_key]
                
                recv_diff = current_peer['recv'] - last_peer['recv']
                sent_diff = current_peer['sent'] - last_peer['sent']
                
                # Handle counter resets
                if recv_diff < 0:
                    recv_diff = current_peer['recv']
                if sent_diff < 0:
                    sent_diff = current_peer['sent']
                
                recv_rate_mbps = (recv_diff * 8) / (time_diff * 1_000_000)
                sent_rate_mbps = (sent_diff * 8) / (time_diff * 1_000_000)
                
                peer_rates[peer_key] = {
                    "sent": round(sent_rate_mbps, 3),
                    "recv": round(recv_rate_mbps, 3)
                }
        
        return peer_rates

# Create a single instance at module level
TRAFFIC_MONITOR = WireGuardTrafficMonitor()
