-- Fixed shared-schema project registry; every query binds tenant explicitly.
CREATE SCHEMA pharos_projects;
REVOKE ALL ON SCHEMA pharos_projects FROM PUBLIC;
CREATE TABLE pharos_projects.projects (
 tenant text COLLATE "C" NOT NULL, project_id text COLLATE "C" NOT NULL, name text NOT NULL,
 PRIMARY KEY(tenant,project_id)
);
CREATE TABLE pharos_projects.checkouts (
 tenant text COLLATE "C" NOT NULL, host_id text COLLATE "C" NOT NULL, path text COLLATE "C" NOT NULL,
 project_id text COLLATE "C" NOT NULL,
 PRIMARY KEY(tenant,project_id,host_id,path), UNIQUE(tenant,host_id,path),
 FOREIGN KEY(tenant,project_id) REFERENCES pharos_projects.projects(tenant,project_id)
);
CREATE TABLE pharos_projects.create_receipts (
 tenant text COLLATE "C" NOT NULL, principal text COLLATE "C" NOT NULL, request_key text COLLATE "C" NOT NULL,
 request_name text NOT NULL, host_id text COLLATE "C" NOT NULL, path text COLLATE "C" NOT NULL,
 project_id text COLLATE "C" NOT NULL,
 PRIMARY KEY(tenant,principal,request_key)
);
