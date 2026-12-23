---
title: Deploy a show to one node
slug: /cookbook/deploy-a-show-to-one-node/
sidebar_label: Deploy a show to one node
sidebar_position: 8
---

# Deploy a show to one node

## Problem

Package a checked show, its venue and deployment binding, packages and assets
into one bundle, send it to a second machine (the node), start it there, and
control it with `status`, `rollback` and `stop`. The laptop can disconnect while
the node keeps running.

## Prerequisites

- The installed `fugue` CLI (`cargo install fugue-lang`, Rust 1.97.1 or newer)
  on the laptop and the node. The node needs the same `fugue` version and must
  accept UDP on port `9443` when it listens.
- A clone of [`cuestra/fugue`](https://github.com/cuestra/fugue) on the laptop
  for the example show and assets. Run the commands below from a directory
  outside the repository, with `REPO` set to the clone path.
- `openssl` on the laptop.
- The example show `examples/lighting-bound.fugue`, venue
  `examples/venue-a.fugue` and deployment binding
  `examples/deployment-a.fugue`, plus `examples/assets/`. They are transcluded
  below.
- For a local loopback test, both "machines" can be this one machine and the
  node address is `127.0.0.1:9443`. For a second machine, replace the address
  with the node's host name or IP address.

## Source

The show is `examples/lighting-bound.fugue`:

```fugue file="examples/lighting-bound.fugue"
```

The venue inventory is `examples/venue-a.fugue`:

```fugue file="examples/venue-a.fugue"
```

The role-to-device binding is `examples/deployment-a.fugue`:

```fugue file="examples/deployment-a.fugue"
```

## Command

On the laptop, create an empty certificate directory outside the repository and
set `REPO` to your repository clone. Copy the example show, venue, deployment
binding and assets into this directory so the project is self-contained:

```sh
REPO=/path/to/your/fugue
mkdir -p ~/fugue-show
cd ~/fugue-show
cp "$REPO/examples/lighting-bound.fugue" .
cp "$REPO/examples/venue-a.fugue" .
cp "$REPO/examples/deployment-a.fugue" .
cp -r "$REPO/examples/assets" .
```

### 1. Make certificates

Both machines prove who they are with certificates signed by one authority you
create:

```sh
openssl req -x509 -newkey ed25519 -nodes -days 3650 -subj "/CN=show CA" \
  -keyout ca-key.pem -out ca.pem

for name in foh laptop; do
  openssl req -newkey ed25519 -nodes -subj "/CN=$name" \
    -keyout $name-key.pem -out $name.csr
  printf 'subjectAltName=DNS:%s\n' $name > $name.ext
  openssl x509 -req -in $name.csr -CA ca.pem -CAkey ca-key.pem -CAcreateserial \
    -days 825 -extfile $name.ext -out $name.pem
done
```

Print the public-key fingerprints used for peer pinning:

```sh
for name in foh laptop; do
  openssl x509 -in $name.pem -noout -pubkey | openssl pkey -pubin -outform DER |
    openssl dgst -sha256 -r | cut -d' ' -f1 > $name.spki
  echo "$name $(cat $name.spki)"
done
```

### 2. Configure and start the node

Create `node.toml` next to the certificates, substituting the laptop fingerprint
from `laptop.spki`:

```sh
LAPTOP=$(cat laptop.spki)
cat > node.toml <<EOF
node = "foh"
listen = "0.0.0.0:9443"
data_root = "data"
ca = "ca.pem"
cert = "foh.pem"
key = "foh-key.pem"

# Where sACN goes: a receiver's address, or a multicast group.
sacn = "239.255.0.1:5568"

[[peer]]
spki_sha256 = "$LAPTOP"
identity = "laptop"
roles = ["controller"]
nodes = ["foh"]
EOF
```

For two machines, copy `ca.pem`, `foh.pem`, `foh-key.pem` and `node.toml` to a
directory on the node and run the next command there. For a local test, run it
in this directory. Keep the node running in this terminal:

```sh
fugue node serve --config node.toml
```

In a second terminal, return to the certificate directory before building the
bundle.

### 3. Build and verify a bundle

```sh
fugue bundle build lighting-bound.fugue \
  --venue venue-a.fugue \
  --deployment deployment-a.fugue \
  --asset-root assets \
  --version 1.0.0 --out show.fgb

fugue bundle verify show.fgb
```

### 4. Deploy and control the node

Use the node's fingerprint in `--expect-spki`, and pass the laptop's certificate
and key. The `NODE` array holds the shared connection options for all controller
commands:

```sh
NODE=(127.0.0.1:9443 --node foh --ca ca.pem --cert laptop.pem \
  --key laptop-key.pem --expect-spki "$(cat foh.spki)")

fugue deploy "${NODE[@]}" --bundle show.fgb
fugue status "${NODE[@]}"
fugue stop "${NODE[@]}"
```

For a second machine, use its address such as `foh.local:9443` in place of
`127.0.0.1:9443`. To change the show, edit it, build with a new `--version`, and
deploy again; the same `NODE` options work for `rollback` after a second deploy.

## Expected output

The certificate loop prints a name and its 64-hex-digit SHA-256 fingerprint for
each identity. The values depend on the generated keys:

```text
foh <64-hex-digit fingerprint>
laptop <64-hex-digit fingerprint>
```

The node prints its listening address and waits:

```text
node `foh` listening on 0.0.0.0:9443
```

`bundle build` writes `show.fgb` and reports the deterministic bundle digest for
this revision and version:

```text
path: show.fgb
bundle: lighting-bound 1.0.0
digest: blake3:4d1107ad32707fb6b2f12b866fa3be9b2c470753e31e7a0fa8278f56db70d939
node: foh
```

`bundle verify` checks the manifest, paths, limits, digests and content hash
without a node:

```text
bundle: lighting-bound 1.0.0
digest: blake3:4d1107ad32707fb6b2f12b866fa3be9b2c470753e31e7a0fa8278f56db70d939
node: foh
```

`deploy` authenticates, verifies, prepares and switches to the new bundle:

```text
receiving
verifying
preparing
switching
node: foh
runtime: running
current: lighting-bound 1.0.0 blake3:4d1107ad32707fb6b2f12b866fa3be9b2c470753e31e7a0fa8278f56db70d939
previous: none
```

`status` reports the running show, last good bundle, release policy and health:

```text
node: foh
runtime: running
current: lighting-bound 1.0.0 blake3:4d1107ad32707fb6b2f12b866fa3be9b2c470753e31e7a0fa8278f56db70d939
previous: none
last good: lighting-bound 1.0.0 blake3:4d1107ad32707fb6b2f12b866fa3be9b2c470753e31e7a0fa8278f56db70d939
release: stop
health: ok
restarts: 0
```

`stop` applies the active bundle's release policy and leaves the node stopped:

```text
node: foh
runtime: stopped
```

The `bundle build`, `bundle verify`, `deploy`, `status` and `stop` commands
exit with status `0`; `node serve` stays running until `SIGTERM`. The
certificate fingerprints above were verified with generated keys; the bundle
digest is deterministic for this revision.

## Why it works

- `ca-key.pem` signs the `foh` and `laptop` certificates. Keep `ca-key.pem`
  private and off the node: anyone holding it can make certificates the node's
  TLS layer accepts. Each side identifies the other by the SHA-256 fingerprint
  of its public key (`spki_sha256` and `--expect-spki`), not by the certificate
  name. Both machines also need roughly the right clock for certificate
  validity.
- `node.toml` paths are relative to the file, so a service manager's working
  directory does not matter. A `controller` peer may deploy, stop, roll back and
  read status; an `operator` may stop, roll back and read status; an `observer`
  may only read status. Add one `[[peer]]` per person or machine.
- `bundle build` runs the checks the node will run, including package,
  validator, asset and preflight checks. It records the show, venue, deployment
  binding, bundled packages, assets, lock, validators and native requirements in
  one bundle with BLAKE3 digests. If a check fails, no bundle is written.
- `deploy` sends the bundle in stages: `receiving`, `verifying`, `preparing`, then
  `switching`. The old show keeps running until the new one has been checked;
  the switch has a short gap while devices change hands. The node keeps running
  when the laptop disconnects, and starts the show again from its initial state
  if the node restarts.
- The `release` setting in the deployment document controls stop behaviour.
  `stop`, the default used by `examples/deployment-a.fugue`, sends zero to every
  sACN universe the show used. `hold` sends nothing, so receivers keep the last
  look for as long as they choose. Audio stops either way.
- `SIGTERM` shuts the node down in an orderly way. Fugue does not install a
  boot service yet; use your service manager if the node should start with the
  machine.

See [Diagnostics and CLI](/reference/diagnostics-cli/) for the deployment
commands and shared options, and
[Program structure and deployment](/reference/program-structure/) for the
production, venue and deployment structures.

## Variations

- **Node behind NAT or a firewall:** replace `listen = "0.0.0.0:9443"` in
  `node.toml` with `connect = "laptop.example:9444"`, then add `--listen` to each
  controller command so the node connects out instead. The node retries every
  few seconds, up to ten times.
- **Rollback after a new deploy:** build the changed show with a new
  `--version`, deploy it, then run `fugue rollback` with the same `NODE`
  connection options. It switches back to the previous bundle and reports the
  restored `current` and the displaced `previous`.
- **Release policy:** set `release: "hold"` in the deployment document when
  receivers should keep their last look on stop or failure instead of receiving
  zeros. Audio stops either way.
- **Native modules:** a node must link the same native modules at the same
  versions as the host that built the bundle. Run your custom Cargo host program
  on both machines in place of `fugue`; it has the same command surface.
- **Listen instead of dial:** `fugue status 0.0.0.0:9444 --listen ...` waits for
  a node configured with `connect`.

## Limits

- Deployment is implemented for one-node bundles in this release. Multi-node
  placement is visible in plans, but the deployment transport here ships and
  controls one node.
- All controller commands require TLS flags (`--ca`, `--cert`, `--key`,
  `--expect-spki`). Certificates expire, and both machines must roughly agree on
  time.
- Neither `stop` nor `hold` is a safety system. If the node loses power or the
  network fails, nothing is sent. Do not rely on Fugue to make anything safe.
- Bundle signing is reserved and not yet implemented. Bundles contain no
  compiled graph, certificates or private keys.
- Common failure codes to check with `status`: `E_DEPLOY_DISCONNECT` (nothing
  answered; check address, node process and UDP 9443), `E_DEPLOY_TLS`
  (certificate expired or wrong authority), `E_DEPLOY_IDENTITY` (fingerprint or
  node name mismatch; restart the node after editing its config),
  `E_DEPLOY_FORBIDDEN` (role not allowed), `E_DEPLOY_BUSY` (another command is
  running), `E_BUNDLE_RUNTIME` / `E_BUNDLE_NATIVE_*` (node runs a different
  `fugue` or host binary), `E_DEPLOY_START` (new show failed; the message says
  where and the old show is restored if there was one),
  `E_DEPLOY_DISCONNECT_SWITCH` (connection dropped during the switch; run
  `status`), `E_DEPLOY_ROLLBACK` (neither show would start) and
  `E_DEPLOY_STORAGE` (node cannot use its data directory).

## Related

- [Language reference: diagnostics and CLI](/reference/diagnostics-cli/)
- [Language reference: program structure and deployment](/reference/program-structure/)
- [Language reference: packages, validators and native modules](/reference/packages/)
- [Language reference: language status](/reference/status/)
- Cookbook: [Bind simple lights to a venue](/cookbook/bind-simple-lights-to-a-venue/)
- Source: `examples/lighting-bound.fugue`, `examples/venue-a.fugue`,
  `examples/deployment-a.fugue`
