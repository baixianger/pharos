-- Shared-schema node/session directory; every query binds tenant explicitly.
CREATE SCHEMA pharos_directory;
REVOKE ALL ON SCHEMA pharos_directory FROM PUBLIC;
CREATE TABLE pharos_directory.manifest (
 singleton boolean NOT NULL DEFAULT true CONSTRAINT manifest_singleton_check CHECK(singleton),
 format_version integer NOT NULL CONSTRAINT manifest_format_version_check CHECK(format_version=2),
 identity_nonce uuid NOT NULL, identity_database text NOT NULL,
 owner_role text NOT NULL, app_role text NOT NULL,
 CONSTRAINT manifest_pkey PRIMARY KEY(singleton),
 CONSTRAINT manifest_check CHECK(owner_role<>app_role)
);
CREATE TABLE pharos_directory.presence (
 tenant text COLLATE "C" NOT NULL, node_id text COLLATE "C" NOT NULL,
 owner_principal text COLLATE "C" NOT NULL, owner_member text COLLATE "C" NOT NULL,
 display_name text NOT NULL, last_seen timestamptz NOT NULL,
 lock_marker boolean NOT NULL DEFAULT true CONSTRAINT presence_lock_marker_check CHECK(lock_marker),
 CONSTRAINT presence_pkey PRIMARY KEY(tenant,node_id)
);
CREATE TABLE pharos_directory.sessions (
 tenant text COLLATE "C" NOT NULL, node_id text COLLATE "C" NOT NULL, session_ref text COLLATE "C" NOT NULL,
 owner_principal text COLLATE "C" NOT NULL, owner_member text COLLATE "C" NOT NULL,
 name text NOT NULL, provider text, project_ref text,
 lock_marker boolean NOT NULL DEFAULT true CONSTRAINT sessions_lock_marker_check CHECK(lock_marker),
 CONSTRAINT sessions_pkey PRIMARY KEY(tenant,node_id,session_ref)
);
CREATE TABLE pharos_directory.session_channels (
 tenant text COLLATE "C" NOT NULL, node_id text COLLATE "C" NOT NULL, session_ref text COLLATE "C" NOT NULL,
 channel_id text COLLATE "C" NOT NULL,
 lock_marker boolean NOT NULL DEFAULT true CONSTRAINT session_channels_lock_marker_check CHECK(lock_marker),
 CONSTRAINT session_channels_pkey PRIMARY KEY(tenant,node_id,session_ref,channel_id),
 CONSTRAINT session_channels_tenant_node_id_session_ref_fkey FOREIGN KEY(tenant,node_id,session_ref) REFERENCES pharos_directory.sessions(tenant,node_id,session_ref) ON DELETE CASCADE
);
