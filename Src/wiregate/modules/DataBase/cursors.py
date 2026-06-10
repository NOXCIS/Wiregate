"""SQLite/PostgreSQL cursor compatibility wrappers.

Extracted from DataBaseManager.py. ``get_redis_manager`` is imported lazily
inside query execution to avoid a circular import at module load time
(DataBaseManager still owns the singleton accessors).
"""

import asyncio
import logging
import threading

import psycopg2.extras

logger = logging.getLogger('wiregate')


class SQLiteCursor:
    """Cursor-like object for SQLite queries to maintain compatibility"""

    def __init__(self, query: str, params: tuple = None, results: list = None):
        self.query = query
        self.params = params or ()
        self.results = results or []
        self.current_index = 0

    @classmethod
    async def create_async(cls, query: str, params: tuple = None):
        """Async factory method to create and initialize cursor"""
        instance = cls(query, params)
        await instance._execute_query()
        return instance

    async def _execute_query(self):
        """Execute the query and store results"""
        from .DataBaseManager import get_redis_manager

        manager = await get_redis_manager()

        try:
            raw_results = await manager.execute_query(self.query, self.params)

            converted_results = []
            for row in raw_results:
                if not isinstance(row, dict):
                    if hasattr(row, 'keys'):
                        row = {str(k): row[k] for k in row.keys()}
                    else:
                        row = dict(row)

                class DictLikeRecord:
                    def __init__(self, data):
                        self._data = data
                        self._keys = list(data.keys())
                        for key, value in data.items():
                            setattr(self, str(key), value)

                    def __getitem__(self, key):
                        return getattr(self, key)

                    def __contains__(self, key):
                        return hasattr(self, key)

                    def __iter__(self):
                        for key in self._keys:
                            yield getattr(self, str(key))

                    def keys(self):
                        return [attr for attr in dir(self) if not attr.startswith('_')]

                    def get(self, key, default=None):
                        return getattr(self, key, default)

                record = DictLikeRecord(row)
                converted_results.append(record)

            self.results = converted_results

        except Exception as e:
            logger.error(f"Failed to execute SQLite query: {self.query}, Error: {e}")
            self.results = []

    def fetchone(self):
        """Fetch one result"""
        if self.current_index < len(self.results):
            result = self.results[self.current_index]
            self.current_index += 1
            return result
        return None

    def fetchall(self):
        """Fetch all results"""
        results = self.results[self.current_index:]
        self.current_index = len(self.results)
        return results

    def __iter__(self):
        """Make cursor iterable"""
        return iter(self.results)


class PostgreSQLCursor:
    """Cursor-like object for PostgreSQL queries to maintain compatibility"""

    def __init__(self, query: str, params: tuple = None, results: list = None):
        self.query = query
        self.params = params or ()
        self.results = results or []
        self.current_index = 0
        self._execute_query()

    def _execute_query(self):
        """Execute the query and store results"""
        from .DataBaseManager import get_redis_manager, get_redis_manager_sync

        try:
            loop = asyncio.get_event_loop()
            if loop.is_running():
                result = None
                exception = None

                def run_in_thread():
                    nonlocal result, exception
                    try:
                        new_loop = asyncio.new_event_loop()
                        asyncio.set_event_loop(new_loop)
                        result = new_loop.run_until_complete(get_redis_manager())
                        new_loop.close()
                    except Exception as e:
                        exception = e

                thread = threading.Thread(target=run_in_thread)
                thread.start()
                thread.join()

                if exception:
                    raise exception
                manager = result
            else:
                manager = loop.run_until_complete(get_redis_manager())
        except RuntimeError:
            manager = get_redis_manager_sync()

        try:
            if manager.__class__.__name__ == 'NoOpManager':
                raise AttributeError(
                    "Database manager initialization failed - cannot execute SQL query"
                )

            if not hasattr(manager, 'postgres_conn'):
                raise AttributeError("DatabaseManager.postgres_conn attribute not found")

            postgres_conn = manager.postgres_conn
            if callable(postgres_conn) and not hasattr(postgres_conn, 'cursor'):
                raise AttributeError(
                    "DatabaseManager.postgres_conn is a function, not a connection object. "
                    "Database manager may not be properly initialized."
                )
            if not hasattr(postgres_conn, 'cursor') or not callable(
                getattr(postgres_conn, 'cursor', None)
            ):
                raise AttributeError(
                    f"DatabaseManager.postgres_conn is not a valid connection object "
                    f"(type: {type(postgres_conn)})"
                )

            with postgres_conn.cursor(cursor_factory=psycopg2.extras.RealDictCursor) as cursor:
                cursor.execute(self.query, self.params)
                rows = cursor.fetchall()

                converted_results = []
                for row in rows:
                    if not isinstance(row, dict):
                        if hasattr(row, 'keys'):
                            row = {str(k): row[k] for k in row.keys()}
                        else:
                            row = dict(row)

                    class DictLikeRecord:
                        def __init__(self, data):
                            self._data = data
                            self._keys = list(data.keys())
                            for key, value in data.items():
                                setattr(self, str(key), value)

                        def __getitem__(self, key):
                            return getattr(self, key)

                        def __contains__(self, key):
                            return hasattr(self, key)

                        def __iter__(self):
                            for key in self._keys:
                                yield getattr(self, str(key))

                        def keys(self):
                            return [attr for attr in dir(self) if not attr.startswith('_')]

                        def get(self, key, default=None):
                            return getattr(self, key, default)

                    record = DictLikeRecord(dict(row))
                    converted_results.append(record)

                self.results = converted_results

        except Exception as e:
            logger.error(f"Failed to execute query: {self.query}, Error: {e}")
            self.results = []

    def fetchone(self):
        """Fetch one result"""
        if self.current_index < len(self.results):
            result = self.results[self.current_index]
            self.current_index += 1
            return result
        return None

    def fetchall(self):
        """Fetch all results"""
        results = self.results[self.current_index:]
        self.current_index = len(self.results)
        return results

    def __iter__(self):
        """Make cursor iterable"""
        return iter(self.results)
