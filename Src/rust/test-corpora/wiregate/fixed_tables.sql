CREATE TABLE IF NOT EXISTS "PeerJobs" (
    "id" VARCHAR PRIMARY KEY,
    "JobID" VARCHAR UNIQUE NOT NULL,
    "Configuration" TEXT NOT NULL,
    "Peer" TEXT NOT NULL,
    "Field" TEXT,
    "Operator" TEXT,
    "Value" TEXT,
    "CreationDate" TIMESTAMP,
    "ExpireDate" TIMESTAMP,
    "Action" TEXT,
    "created_at" TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS "PeerJobLogs" (
    "id" VARCHAR PRIMARY KEY,
    "LogID" VARCHAR UNIQUE NOT NULL,
    "JobID" VARCHAR NOT NULL,
    "LogDate" TIMESTAMP,
    "Status" BOOLEAN,
    "Message" TEXT,
    "created_at" TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS "brute_force_attempts" (
    "identifier" VARCHAR PRIMARY KEY,
    "attempts" INTEGER DEFAULT 0,
    "locked_until" TIMESTAMP,
    "last_attempt" TIMESTAMP,
    "updated_at" TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS "tlspipe_routes" (
    "config_name" VARCHAR PRIMARY KEY,
    "password_encrypted" TEXT NOT NULL,
    "wireguard_port" INTEGER NOT NULL,
    "tls_server_name" TEXT,
    "enabled" INTEGER DEFAULT 1,
    "created_at" TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    "updated_at" TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS "wgtcptunnel_routes" (
    "config_name" VARCHAR PRIMARY KEY,
    "tcp_port" INTEGER NOT NULL,
    "wireguard_port" INTEGER NOT NULL,
    "use_websocket" INTEGER DEFAULT 0,
    "max_connections" INTEGER,
    "max_queue_size" INTEGER,
    "use_tls" INTEGER DEFAULT 0,
    "tls_cert_path" VARCHAR,
    "tls_key_path" VARCHAR,
    "tls_ca_path" VARCHAR,
    "enabled" INTEGER DEFAULT 1,
    "created_at" TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    "updated_at" TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS DashboardAPIKeys (
    KeyId VARCHAR(16) NOT NULL PRIMARY KEY,
    KeyHash VARCHAR(72) NOT NULL,
    CreatedAt TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    ExpiredAt TIMESTAMP
);

CREATE TABLE IF NOT EXISTS PeerShareLinks (
    ShareID VARCHAR NOT NULL PRIMARY KEY,
    Configuration VARCHAR NOT NULL,
    Peer VARCHAR NOT NULL,
    ExpireDate TIMESTAMP,
    SharedDate TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);
