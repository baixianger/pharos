//! Channel files, versions, signed download URLs, and Channel memories.
use serde_json::{Value, json};

pub(super) fn install(doc: &mut Value) {
    let schemas = doc["components"]["schemas"].as_object_mut().unwrap();
    schemas.insert(
        "ServerChannelFile".into(),
        json!({
            "type": "object",
            "required": [
                "fileId", "channelId", "name", "version", "blobId",
                "sizeBytes", "contentType", "sha256", "uploaderKind", "uploaderId", "createdAt"
            ],
            "properties": {
                "fileId": {"type": "string"},
                "channelId": {"type": "string"},
                "name": {"type": "string"},
                "version": {"type": "integer"},
                "blobId": {"type": "string"},
                "sizeBytes": {"type": "integer"},
                "contentType": {"type": "string"},
                "sha256": {"type": "string"},
                "uploaderKind": {"type": "string", "enum": ["user", "agent"]},
                "uploaderId": {"type": "string"},
                "createdAt": {"type": "integer"}
            }
        }),
    );
    schemas.insert(
        "ServerChannelFileEnvelope".into(),
        json!({
            "type": "object",
            "required": ["file"],
            "properties": { "file": { "$ref": "#/components/schemas/ServerChannelFile" } }
        }),
    );
    schemas.insert(
        "ServerChannelFileList".into(),
        json!({
            "type": "object",
            "required": ["files"],
            "properties": { "files": { "type": "array", "items": { "$ref": "#/components/schemas/ServerChannelFile" } } }
        }),
    );
    schemas.insert(
        "ServerChannelFileVersionList".into(),
        json!({
            "type": "object",
            "required": ["versions"],
            "properties": { "versions": { "type": "array", "items": { "$ref": "#/components/schemas/ServerChannelFile" } } }
        }),
    );
    schemas.insert(
        "ServerChannelFileJsonUpload".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["name", "contentType", "contentBase64"],
            "properties": {
                "name": {"type": "string"},
                "contentType": {"type": "string"},
                "contentBase64": {"type": "string"}
            }
        }),
    );
    schemas.insert(
        "ServerChannelFileDownloadUrlRequest".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "version": {"type": "integer", "minimum": 1},
                "ttlSeconds": {"type": "integer", "minimum": 1, "maximum": 3600}
            }
        }),
    );
    schemas.insert(
        "ServerChannelFileDownloadUrlResponse".into(),
        json!({
            "type": "object",
            "required": ["token", "url", "fileId", "version", "expiresAt"],
            "properties": {
                "token": {"type": "string"},
                "url": {"type": "string"},
                "fileId": {"type": "string"},
                "version": {"type": "integer"},
                "expiresAt": {"type": "integer"}
            }
        }),
    );
    schemas.insert(
        "ServerChannelFileDeleteResponse".into(),
        json!({
            "type": "object",
            "required": ["fileId", "deletedVersions", "revokedMemories", "enqueuedBlobs"],
            "properties": {
                "fileId": {"type": "string"},
                "deletedVersions": {"type": "integer"},
                "revokedMemories": {"type": "integer"},
                "enqueuedBlobs": {"type": "integer"}
            }
        }),
    );
    schemas.insert(
        "ServerChannelMemory".into(),
        json!({
            "type": "object",
            "required": [
                "memoryId", "channelId", "version", "scope",
                "sourceMessageIds", "sourceFileIds", "authorKind", "authorId",
                "blobId", "inlineSummary", "expiresAt", "createdAt"
            ],
            "properties": {
                "memoryId": {"type": "string"},
                "channelId": {"type": "string"},
                "version": {"type": "integer"},
                "scope": {"type": "string"},
                "sourceMessageIds": {"type": "array", "items": {"type": "string"}},
                "sourceFileIds": {"type": "array", "items": {"type": "string"}},
                "authorKind": {"type": "string", "enum": ["user", "agent"]},
                "authorId": {"type": "string"},
                "blobId": {"type": "string"},
                "inlineSummary": {"type": "string"},
                "expiresAt": {"type": ["integer", "null"]},
                "createdAt": {"type": "integer"},
                "body": {"type": ["string", "null"]}
            }
        }),
    );
    schemas.insert(
        "ServerChannelMemoryEnvelope".into(),
        json!({
            "type": "object",
            "required": ["memory"],
            "properties": { "memory": { "$ref": "#/components/schemas/ServerChannelMemory" } }
        }),
    );
    schemas.insert(
        "ServerChannelMemoryList".into(),
        json!({
            "type": "object",
            "required": ["memories"],
            "properties": { "memories": { "type": "array", "items": { "$ref": "#/components/schemas/ServerChannelMemory" } } }
        }),
    );
    schemas.insert(
        "ServerChannelMemoryCreateRequest".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["scope", "inlineSummary", "body"],
            "properties": {
                "memoryId": {"type": ["string", "null"]},
                "scope": {"type": "string"},
                "sourceMessageIds": {"type": "array", "items": {"type": "string"}},
                "sourceFileIds": {"type": "array", "items": {"type": "string"}},
                "inlineSummary": {"type": "string"},
                "body": {"type": "string"},
                "expiresAt": {"type": ["integer", "null"]}
            }
        }),
    );
    schemas.insert(
        "ServerChannelMemoryRevokeResponse".into(),
        json!({
            "type": "object",
            "required": ["memoryId", "revokedVersions"],
            "properties": {
                "memoryId": {"type": "string"},
                "revokedVersions": {"type": "integer"}
            }
        }),
    );

    let agent_security = json!([
        {"ServerSessionCookie":[]},
        {"ServerSecureSessionCookie":[]},
        {"ServerUserBearer":[]},
        {"ServerAgentBearer":[]}
    ]);
    let base = "/api/v1/tenants/{tenantId}/channels/{channelId}";

    let err_responses = || {
        json!({
            "400": {"description":"Invalid request","content":{"application/json":{"schema":{"$ref":"#/components/schemas/HostedError"}}}},
            "401": {"description":"Unauthorized","content":{"application/json":{"schema":{"$ref":"#/components/schemas/HostedError"}}}},
            "403": {"description":"Forbidden","content":{"application/json":{"schema":{"$ref":"#/components/schemas/HostedError"}}}},
            "404": {"description":"Not found","content":{"application/json":{"schema":{"$ref":"#/components/schemas/HostedError"}}}},
            "503": {"description":"Unavailable","content":{"application/json":{"schema":{"$ref":"#/components/schemas/HostedError"}}}}
        })
    };

    // POST /files
    let mut upload_op = json!({
        "operationId": "uploadServerChannelFile",
        "x-pharos-role": "server",
        "x-pharos-schema-status": "incomplete",
        "security": agent_security,
        "description": "Upload a file to a Channel library (JSON base64 or raw binary with x-pharos-file-name). Requires current tenant/Channel membership (channel.post for Agents) and one trusted Origin.",
        "parameters": [{"name":"Origin","in":"header","required":true,"schema":{"type":"string"}}],
        "requestBody": {
            "required": true,
            "content": {
                "application/json": {"schema": {"$ref": "#/components/schemas/ServerChannelFileJsonUpload"}},
                "application/octet-stream": {"schema": {"type": "string", "format": "binary"}}
            }
        },
        "responses": err_responses()
    });
    upload_op["responses"]["200"] = json!({
        "description": "Uploaded",
        "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerChannelFileEnvelope"}}}
    });
    doc["paths"][format!("{base}/files")]["post"] = upload_op;

    // GET /files
    let mut list_files_op = json!({
        "operationId": "listServerChannelFiles",
        "x-pharos-role": "server",
        "x-pharos-schema-status": "incomplete",
        "security": agent_security,
        "description": "List active Channel files. Requires current tenant and Channel membership (channel.read for Agents).",
        "responses": err_responses()
    });
    list_files_op["responses"]["200"] = json!({
        "description": "Success",
        "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerChannelFileList"}}}
    });
    doc["paths"][format!("{base}/files")]["get"] = list_files_op;

    // GET /files/{fileId}/versions
    let mut versions_op = json!({
        "operationId": "listServerChannelFileVersions",
        "x-pharos-role": "server",
        "x-pharos-schema-status": "incomplete",
        "security": agent_security,
        "description": "List active versions of a Channel file. Requires current tenant and Channel membership (channel.read for Agents).",
        "responses": err_responses()
    });
    versions_op["responses"]["200"] = json!({
        "description": "Success",
        "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerChannelFileVersionList"}}}
    });
    doc["paths"][format!("{base}/files/{{fileId}}/versions")]["get"] = versions_op;

    // POST /files/{fileId}/download-url
    let mut mint_op = json!({
        "operationId": "mintServerChannelFileDownloadUrl",
        "x-pharos-role": "server",
        "x-pharos-schema-status": "incomplete",
        "security": agent_security,
        "description": "Mint a short-lived signed download URL for a file version. Requires Origin and either live Channel membership or an @-mention message_file_grants entry.",
        "parameters": [{"name":"Origin","in":"header","required":true,"schema":{"type":"string"}}],
        "requestBody": {
            "required": false,
            "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerChannelFileDownloadUrlRequest"}}}
        },
        "responses": err_responses()
    });
    mint_op["responses"]["200"] = json!({
        "description": "Signed download URL minted",
        "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerChannelFileDownloadUrlResponse"}}}
    });
    doc["paths"][format!("{base}/files/{{fileId}}/download-url")]["post"] = mint_op;

    // GET /api/v1/files/signed/{token}
    let mut signed_op = json!({
        "operationId": "downloadSignedChannelFile",
        "x-pharos-role": "server",
        "x-pharos-schema-status": "incomplete",
        "security": [],
        "description": "Download a Channel file via short-lived HMAC-SHA256 signed URL. Re-verifies signature, expiry, live membership/grant, and non-deleted status before streaming bytes.",
        "responses": err_responses()
    });
    signed_op["responses"]["200"] = json!({
        "description": "File bytes",
        "headers": {
            "Cache-Control": {"required": true, "schema": {"const": "no-store"}},
            "X-Content-Type-Options": {"required": true, "schema": {"const": "nosniff"}}
        },
        "content": {"*/*": {"schema": {"type": "string", "format": "binary"}}}
    });
    doc["paths"]["/api/v1/files/signed/{token}"]["get"] = signed_op;

    // DELETE /files/{fileId}
    let mut delete_file_op = json!({
        "operationId": "deleteServerChannelFile",
        "x-pharos-role": "server",
        "x-pharos-schema-status": "incomplete",
        "security": agent_security,
        "description": "Soft-delete a Channel file and invalidate derived Channel memories. Requires Origin and Channel membership.",
        "parameters": [{"name":"Origin","in":"header","required":true,"schema":{"type":"string"}}],
        "responses": err_responses()
    });
    delete_file_op["responses"]["200"] = json!({
        "description": "Deleted",
        "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerChannelFileDeleteResponse"}}}
    });
    doc["paths"][format!("{base}/files/{{fileId}}")]["delete"] = delete_file_op;

    // GET /memories
    let mut list_mem_op = json!({
        "operationId": "listServerChannelMemories",
        "x-pharos-role": "server",
        "x-pharos-schema-status": "incomplete",
        "security": agent_security,
        "description": "List non-revoked, unexpired Channel memories. Requires Channel membership.",
        "responses": err_responses()
    });
    list_mem_op["responses"]["200"] = json!({
        "description": "Success",
        "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerChannelMemoryList"}}}
    });
    doc["paths"][format!("{base}/memories")]["get"] = list_mem_op;

    // POST /memories
    let mut create_mem_op = json!({
        "operationId": "createServerChannelMemory",
        "x-pharos-role": "server",
        "x-pharos-schema-status": "incomplete",
        "security": agent_security,
        "description": "Create or update a versioned Channel memory. Stores body in BlobStore before DB commit. Requires Origin and Channel membership.",
        "parameters": [{"name":"Origin","in":"header","required":true,"schema":{"type":"string"}}],
        "requestBody": {
            "required": true,
            "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerChannelMemoryCreateRequest"}}}
        },
        "responses": err_responses()
    });
    create_mem_op["responses"]["200"] = json!({
        "description": "Created",
        "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerChannelMemoryEnvelope"}}}
    });
    doc["paths"][format!("{base}/memories")]["post"] = create_mem_op;

    // DELETE /memories/{memoryId}
    let mut revoke_mem_op = json!({
        "operationId": "revokeServerChannelMemory",
        "x-pharos-role": "server",
        "x-pharos-schema-status": "incomplete",
        "security": agent_security,
        "description": "Revoke a Channel memory and enqueue unreferenced blobs for GC. Requires Origin and Channel membership.",
        "parameters": [{"name":"Origin","in":"header","required":true,"schema":{"type":"string"}}],
        "responses": err_responses()
    });
    revoke_mem_op["responses"]["200"] = json!({
        "description": "Revoked",
        "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerChannelMemoryRevokeResponse"}}}
    });
    doc["paths"][format!("{base}/memories/{{memoryId}}")]["delete"] = revoke_mem_op;
}
