"""
Distributed Rate Limiting Configuration
Provides configuration management for distributed rate limiting features

Now sources all values from the centralised :class:`~wiregate.modules.Config.Settings.Settings`
singleton instead of scattered ``os.getenv`` calls.
"""
from typing import Dict, Any

from ..Config.Settings import settings


class DistributedRateLimitConfig:
    """Configuration for distributed rate limiting"""

    def __init__(self):
        # All values are sourced from the centralised Settings singleton.
        self.config = {
            'enabled': settings.distributed_rate_limit_enabled,
            'redis_cluster_enabled': settings.redis_cluster_enabled,
            'redis_cluster_nodes': settings.redis_cluster_nodes,
            'default_limits': {
                'api_requests': settings.api_rate_limit,
                'auth_requests': settings.auth_rate_limit,
                'burst_requests': settings.burst_rate_limit,
                'window_seconds': settings.rate_limit_window,
                'burst_window_seconds': settings.burst_window,
            },
            'advanced_features': {
                'sliding_window_enabled': settings.sliding_window_enabled,
                'burst_protection_enabled': settings.burst_protection_enabled,
                'adaptive_limits_enabled': settings.adaptive_limits_enabled,
                'geo_distributed_enabled': settings.geo_distributed_enabled,
            },
            'monitoring': {
                'metrics_enabled': settings.rate_limit_metrics_enabled,
                'alert_threshold': settings.rate_limit_alert_threshold,
                'cleanup_interval': settings.rate_limit_cleanup_interval,
            },
        }

    def get_config(self, section: str = None, key: str = None) -> Any:
        """Get configuration value"""
        if section is None:
            return self.config

        if key is None:
            return self.config.get(section, {})

        return self.config.get(section, {}).get(key)

    def update_config(self, section: str, key: str, value: Any) -> bool:
        """Update configuration value"""
        try:
            if section not in self.config:
                self.config[section] = {}
            self.config[section][key] = value
            return True
        except Exception:
            return False

    def get_rate_limits_for_endpoint(self, endpoint: str) -> Dict[str, int]:
        """Get rate limits for a specific endpoint"""
        endpoint_limits = {
            '/authenticate': {
                'limit': self.get_config('default_limits', 'auth_requests'),
                'window': self.get_config('default_limits', 'window_seconds'),
                'burst_limit': self.get_config('default_limits', 'burst_requests'),
            },
            '/api/': {
                'limit': self.get_config('default_limits', 'api_requests'),
                'window': self.get_config('default_limits', 'window_seconds'),
                'burst_limit': self.get_config('default_limits', 'burst_requests'),
            },
            'default': {
                'limit': self.get_config('default_limits', 'api_requests'),
                'window': self.get_config('default_limits', 'window_seconds'),
                'burst_limit': self.get_config('default_limits', 'burst_requests'),
            },
        }

        for pattern, limits in endpoint_limits.items():
            if endpoint.startswith(pattern):
                return limits

        return endpoint_limits['default']

    def is_feature_enabled(self, feature: str) -> bool:
        """Check if a feature is enabled"""
        return self.get_config('advanced_features', feature) or False

    def get_redis_cluster_config(self) -> Dict[str, Any]:
        """Get Redis cluster configuration"""
        return {
            'enabled': self.get_config('redis_cluster_enabled'),
            'nodes': self.get_config('redis_cluster_nodes'),
            'password': settings.redis_password,
            'timeout': settings.redis_timeout,
            'max_connections': settings.redis_max_connections,
        }


# Global configuration instance
distributed_rate_limit_config = DistributedRateLimitConfig()
