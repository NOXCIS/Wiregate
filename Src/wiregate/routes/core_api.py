"""FastAPI Main API Router — facade over the split core/ subpackage.

All endpoint implementations live in `wiregate/routes/core/*.py`.
This file re-exports a unified router so that existing imports continue to work:

    from ..routes.core_api import router as main_api_router   # App.py
    from wiregate.routes.core_api import get_ws_manager         # dashboard.py
"""
from fastapi import APIRouter

from .core.configurations import router as config_router
from .core.peers import router as peer_router
from .core.dashboard import router as dashboard_router
from .core.hooks import router as hooks_router
from .core.pools import router as pools_router
from .core.tunnel import router as tunnel_router
from .core.cloudflare import router as cloudflare_router
from .core.websocket import router as ws_router, get_ws_manager

router = APIRouter()
router.include_router(config_router)
router.include_router(peer_router)
router.include_router(dashboard_router)
router.include_router(hooks_router)
router.include_router(pools_router)
router.include_router(tunnel_router)
router.include_router(cloudflare_router)
router.include_router(ws_router)
