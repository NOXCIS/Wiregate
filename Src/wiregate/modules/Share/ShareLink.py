from datetime import datetime
import uuid
import logging

from ..DataBase.Accessors import get_db

logger = logging.getLogger(__name__)


class PeerShareLink:
    def __init__(self, ShareID: str, Configuration: str, Peer: str, ExpireDate: datetime, ShareDate: datetime):
        self.ShareID = ShareID
        self.Peer = Peer
        self.Configuration = Configuration
        self.ShareDate = ShareDate
        self.ExpireDate = ExpireDate

    def toJson(self):
        expire = self.ExpireDate
        if isinstance(expire, datetime):
            expire = expire.isoformat()
        return {
            "ShareID": self.ShareID,
            "Peer": self.Peer,
            "Configuration": self.Configuration,
            "ExpireDate": expire
        }

class PeerShareLinks:
    def __init__(self):
        self.Links: list[PeerShareLink] = []
        self._initialized = False

    async def ensure_initialized(self):
        """Ensure the share links are initialized (call from async context)"""
        if not self._initialized:
            await self._init_async()
    
    async def _init_async(self):
        """Async initialization"""
        if self._initialized:
            return
        
        manager = await get_db()
        table_exists = await manager.table_exists('PeerShareLinks')
        
        if not table_exists:
            await manager.execute_query(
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
        manager = await get_db()
        rows = await manager.execute_query(
            "SELECT * FROM PeerShareLinks WHERE ExpireDate IS NULL OR ExpireDate > CURRENT_TIMESTAMP")
        for row in rows:
            self.Links.append(PeerShareLink(
                ShareID=row.get('ShareID') or row.get('shareid'),
                Configuration=row.get('Configuration') or row.get('configuration'),
                Peer=row.get('Peer') or row.get('peer'),
                ExpireDate=row.get('ExpireDate') or row.get('expiredate'),
                ShareDate=row.get('SharedDate') or row.get('shareddate'),
            ))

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
            manager = await get_db()
            if len(existing_links) > 0:
                await manager.execute_query(
                    "UPDATE PeerShareLinks SET ExpireDate = CURRENT_TIMESTAMP WHERE Configuration = $1 AND Peer = $2",
                    (Configuration, Peer,))
            await manager.execute_query(
                "INSERT INTO PeerShareLinks (ShareID, Configuration, Peer, ExpireDate) VALUES ($1, $2, $3, $4)",
                (newShareID, Configuration, Peer, ExpireDate,))
            await self.__getSharedLinks()
        except Exception as e:
            return False, str(e)
        return True, newShareID

    async def updateLinkExpireDate(self, ShareID, ExpireDate: datetime = None) -> tuple[bool, str]:
        await self.ensure_initialized()
        manager = await get_db()
        await manager.execute_query(
            "UPDATE PeerShareLinks SET ExpireDate = $1 WHERE ShareID = $2", (ExpireDate, ShareID,))
        await self.__getSharedLinks()
        return True, ""


AllPeerShareLinks: PeerShareLinks = PeerShareLinks()
