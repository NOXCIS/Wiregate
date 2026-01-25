from datetime import datetime
import uuid
import logging

from ..DataBase import (
    sqlSelect, sqlUpdate
)

logger = logging.getLogger(__name__)





class PeerShareLink:
    def __init__(self, ShareID: str, Configuration: str, Peer: str, ExpireDate: datetime, ShareDate: datetime):
        self.ShareID = ShareID
        self.Peer = Peer
        self.Configuration = Configuration
        self.ShareDate = ShareDate
        self.ExpireDate = ExpireDate

    def toJson(self):
        return {
            "ShareID": self.ShareID,
            "Peer": self.Peer,
            "Configuration": self.Configuration,
            "ExpireDate": self.ExpireDate
        }

class PeerShareLinks:
    def __init__(self):
        self.Links: list[PeerShareLink] = []
        self._initialized = False
        # Defer async initialization - will be called on first use or during startup
        # This avoids issues with asyncio.run() when an event loop is already running
        try:
            import asyncio
            # Check if event loop is already running
            try:
                loop = asyncio.get_running_loop()
                # Event loop already running, defer initialization
                logger.debug("Event loop already running, deferring PeerShareLinks initialization")
            except RuntimeError:
                # No event loop, safe to use asyncio.run()
                asyncio.run(self._init_async())
        except Exception as e:
            logger.warning(f"Failed to initialize PeerShareLinks: {e}")

    async def ensure_initialized(self):
        """Ensure the share links are initialized (call from async context)"""
        if not self._initialized:
            await self._init_async()
    
    async def _init_async(self):
        """Async initialization"""
        if self._initialized:
            return
        
        # Check if table exists using database-agnostic approach
        from wiregate.modules.DataBase import get_redis_manager
        from wiregate.modules.DataBase.DataBaseManager import SQLiteDatabaseManager
        manager = await get_redis_manager()
        
        # Detect database type - SQLiteDatabaseManager uses async methods
        is_sqlite = isinstance(manager, SQLiteDatabaseManager)
        table_exists = False
        
        if is_sqlite:
            # SQLite manager - use async table_exists
            try:
                if hasattr(manager, 'table_exists'):
                    table_exists = await manager.table_exists('PeerShareLinks')
                else:
                    cursor = await sqlSelect("SELECT name FROM sqlite_master WHERE type='table' AND name='PeerShareLinks'")
                    result = cursor.fetchall() if cursor else []
                    table_exists = len(result) > 0
            except Exception as e:
                logger.warning(f"Failed to check if PeerShareLinks table exists: {e}")
                table_exists = False
        elif hasattr(manager, 'table_exists'):
            # PostgreSQL/Redis manager (sync table_exists)
            table_exists = manager.table_exists('PeerShareLinks')
        
        if not table_exists:
            await sqlUpdate(
                """
                    CREATE TABLE IF NOT EXISTS PeerShareLinks (
                        ShareID VARCHAR NOT NULL PRIMARY KEY, 
                        Configuration VARCHAR NOT NULL, 
                        Peer VARCHAR NOT NULL,
                        ExpireDate TIMESTAMP,
                        SharedDate TIMESTAMP DEFAULT CURRENT_TIMESTAMP
                    )
                """
            )
        await self.__getSharedLinks()
        self._initialized = True

    async def __getSharedLinks(self):
        self.Links.clear()
        cursor = await sqlSelect(
            "SELECT * FROM PeerShareLinks WHERE ExpireDate IS NULL OR ExpireDate > CURRENT_TIMESTAMP")
        allLinks = cursor.fetchall()
        for link in allLinks:
            self.Links.append(PeerShareLink(*link))

    async def getLink(self, Configuration: str, Peer: str) -> list[PeerShareLink]:
        await self.ensure_initialized()
        await self.__getSharedLinks()
        return list(filter(lambda x: x.Configuration == Configuration and x.Peer == Peer, self.Links))

    async def getLinkByID(self, ShareID: str) -> list[PeerShareLink]:
        await self.ensure_initialized()
        await self.__getSharedLinks()
        return list(filter(lambda x: x.ShareID == ShareID, self.Links))

    async def addLink(self, Configuration: str, Peer: str, ExpireDate: datetime = None) -> tuple[bool, str]:
        await self.ensure_initialized()
        try:
            newShareID = str(uuid.uuid4())
            existing_links = await self.getLink(Configuration, Peer)
            if len(existing_links) > 0:
                await sqlUpdate(
                    "UPDATE PeerShareLinks SET ExpireDate = CURRENT_TIMESTAMP WHERE Configuration = %s AND Peer = %s",
                    (Configuration, Peer,))
            await sqlUpdate("INSERT INTO PeerShareLinks (ShareID, Configuration, Peer, ExpireDate) VALUES (%s, %s, %s, %s)",
                      (newShareID, Configuration, Peer, ExpireDate,))
            await self.__getSharedLinks()
        except Exception as e:
            return False, str(e)
        return True, newShareID

    async def updateLinkExpireDate(self, ShareID, ExpireDate: datetime = None) -> tuple[bool, str]:
        await self.ensure_initialized()
        await sqlUpdate("UPDATE PeerShareLinks SET ExpireDate = %s WHERE ShareID = %s;", (ExpireDate, ShareID,))
        await self.__getSharedLinks()
        return True, ""


AllPeerShareLinks: PeerShareLinks = PeerShareLinks()
