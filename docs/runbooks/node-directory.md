---
summary: A Node publishes only Sessions its owner explicitly selects; private mappings bind each opaque reference to the verified local Node and Session.
---

# Publish a Node Session

The Server must have its Node directory routes enabled, and the Node must be enrolled in the same tenant. Keep the device credential, owner token and mapping files in owner-only files (`0600` or narrower), in a private directory. Obtain credentials through the credential registry; pass file paths to the CLI, not credential values. The Server URL and origin must refer to the same origin; plain HTTP is accepted only on loopback.

Enroll with `pharos node enroll`, supplying `--base-url`, `--origin`, `--tenant`, `--cookie-file`, `--node-dir` and a new `--device-file`. The resulting versioned device file binds the Server's signing-key-derived Node ID to this daemon's distinct local Node ID. It contains the Node credential and is private.

An older device file without `bindingVersion` and `localNodeId` cannot enable the hosted owner bridge. Keep the old file and explicitly verify it against the live Server and this Node's signing key:

```text
pharos node reverify --base-url SERVER --origin SERVER_ORIGIN --tenant TENANT \
  --device-file OLD_PRIVATE_DEVICE --node-dir NODE_DATA_DIR --out NEW_PRIVATE_DEVICE
```

The new output path must not exist. Reverification does not infer the local identity and does not modify the old file. A mismatch or unavailable Server must be resolved before using the binding.

## Select and publish

Create an owner-only directory with mode `0700`, then choose a local Session through the owner connection. Create a private mapping for that Session; repeat for each Session you explicitly share:

```text
pharos node-directory grant --device-file PRIVATE_DEVICE --node-dir NODE_DATA_DIR \
  --mapping-dir PRIVATE_MAPPING_DIR --owner-base LOOPBACK_NODE_URL --owner-token-file PRIVATE_OWNER_TOKEN \
  --session-id LOCAL_SESSION_ID --name DISPLAY_NAME --expires-at UNIX_SECONDS \
  --channel-id CHANNEL_ID
```

`--channel-id` is optional; without it the publication is visible only to its owner. Optional `--provider-type` and `--project-ref` add explicitly selected metadata. The command verifies the active Server enrollment, this Node's signing key and local identity, and the owner Node's Session inventory before creating a random opaque `sessionRef`. It creates the local `session.open` mapping only; it does not publish anything and does not grant `session.send`, `session.cancel` or HITL authority.

Send a presence update or publish the selected mapping explicitly:

```text
pharos node-directory presence --device-file PRIVATE_DEVICE --node-dir NODE_DATA_DIR --display-name DISPLAY_NAME
pharos node-directory publish --device-file PRIVATE_DEVICE --node-dir NODE_DATA_DIR \
  --mapping-dir PRIVATE_MAPPING_DIR --session-ref SESSION_REF --owner-base LOOPBACK_NODE_URL --owner-token-file PRIVATE_OWNER_TOKEN
```

Only the opaque reference and selected display name, provider, project reference and channel IDs are sent to the Server. The local Session ID, private paths and tokens stay on the Node. No command automatically discovers and uploads the machine's Session inventory. Presence is a timestamped observation, not proof that a Session is executable.

## Owner connection and revocation

To enable owner-only resolution, configure the Node daemon with `PHAROS_NODE_DEVICE_FILE` pointing to the versioned private device file and `PHAROS_NODE_DIRECTORY_GRANT_DIR` pointing to the fixed private mapping directory (owner 0700, each mapping 0600). Create that directory explicitly before using the grant command. If the separately authorized native human-interaction bridge is enabled, `PHAROS_NODE_HITL_GRANT_FILE` points to its own private grant; it is independent of the directory mapping. These settings are file paths, not credentials.

An authenticated owner connection can call `POST /api/v1/node/directory/resolve` with the exact `serverOrigin`, `tenantId`, `serverNodeId` and `sessionRef`. The Node checks the mapping and local Session, then rechecks the active Server enrollment before returning the local ID to that owner connection. A `403` means the binding or authorization did not match; a `503` means verification was unavailable. A caller must not guess the local ID when either occurs. Responses use `Cache-Control: no-store`.

## Resolve the owner's Machine

Machine details use a separate owner-only operation, `POST /api/v1/node/directory/resolve-node`. Send exactly `serverOrigin`, `tenantId` and `serverNodeId`; a successful response contains only `localNodeId`. The daemon must have a valid `PHAROS_NODE_DEVICE_FILE` binding and a configured allowed browser origin. This operation does not require a Session mapping directory and grants no Session access.

Include the owner bearer and exactly one `Origin` matching the configured browser origin. Before returning the local Node ID, the daemon rechecks private device/signing state, the live active Server enrollment and this host's local identity. Missing or invalid owner authentication returns `401`; a mismatched binding or Origin returns `403`; malformed input returns `400`; unavailable verification returns `503`. Responses use `Cache-Control: no-store`. A caller must keep unavailable or ambiguous mapping unresolved rather than infer a local Node ID. Machine detail requests still require the separate owner-authenticated connection.

To stop sharing, run:

```text
pharos node-directory unpublish --device-file PRIVATE_DEVICE --node-dir NODE_DATA_DIR --mapping-dir PRIVATE_MAPPING_DIR --session-ref SESSION_REF
```

Revoke local resolution explicitly with `pharos node-directory revoke --device-file PRIVATE_DEVICE --node-dir NODE_DATA_DIR --mapping-dir PRIVATE_MAPPING_DIR --session-ref SESSION_REF --revision CURRENT_REVISION`. The revision check rejects concurrent changes; repeat with the current revision only after inspecting the mapping. For the earlier unreleased single-file format, `pharos node-directory import --device-file PRIVATE_DEVICE --node-dir NODE_DATA_DIR --mapping-dir PRIVATE_MAPPING_DIR --from PRIVATE_MAPPING` copies a valid binding into the directory without overwriting the original. This is a WIP transition, not a claim of an existing deployment. Local resolution rechecks the file on each request. Unpublishing still works with an expired or disabled mapping, provided the Node enrollment remains active. If the Node credential is revoked first, directory entries from that enrollment are no longer shown to authorized readers; perform any desired directory cleanup while the credential remains active. Neither unpublishing nor disabling a mapping stops an active provider turn.
