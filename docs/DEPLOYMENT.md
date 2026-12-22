# Deploying a show

This guide sends an example lighting show from your laptop to a second machine,
the *node*, which then runs it on its own. The laptop can disconnect.

The rules behind it are in [DISTRIBUTED.md](DISTRIBUTED.md) §§11–16 and every
command option is in [CLI.md](CLI.md) §9.

You need `fugue` and `openssl` on the laptop, `fugue` on the node, and a
checkout of this repository on the laptop. Both `fugue` programs should be the
same version. The node must accept UDP on port 9443.

The example show is placed on a node called `foh`, so that is this node's name.
Replace `foh.local` with the node's host name or IP address.

## 1. Make certificates

Both machines prove who they are with certificates signed by one authority that
you create. On the laptop, in an empty directory outside any repository:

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

Each side recognises the other by the fingerprint of its public key, not by the
name in the certificate. Print both:

```sh
for name in foh laptop; do
  openssl x509 -in $name.pem -noout -pubkey | openssl pkey -pubin -outform DER |
    openssl dgst -sha256 -r | cut -d' ' -f1 > $name.spki
  echo "$name $(cat $name.spki)"
done
```

Keep `ca-key.pem` private and off the node: anyone who has it can make
certificates your node's TLS layer accepts. Certificates also expire, and both
machines need roughly the right time to check them.

## 2. Set up the node

Copy `ca.pem`, `foh.pem` and `foh-key.pem` to a directory on the node. Next to
them create `node.toml`, with the *laptop's* fingerprint:

```toml
node = "foh"
listen = "0.0.0.0:9443"
data_root = "data"
ca = "ca.pem"
cert = "foh.pem"
key = "foh-key.pem"

# Where sACN goes: a receiver's address, or a multicast group. This is the
# standard group for universe 1.
sacn = "239.255.0.1:5568"

[[peer]]
spki_sha256 = "<contents of laptop.spki>"
identity = "laptop"
roles = ["controller"]
nodes = ["foh"]
```

Paths are relative to the file. A `controller` may do everything, an `operator`
may stop, roll back and read the status, and an `observer` may only read the
status. Add one `[[peer]]` for each person or machine.

Start it:

```sh
fugue node serve --config node.toml
```

It prints ``node `foh` listening on 0.0.0.0:9443`` and waits. Fugue does not
install a boot service yet, so use your service manager if the node should start
with the machine. `SIGTERM` shuts it down in an orderly way.

## 3. Build a bundle

A bundle holds the show, its packages and its assets, so the node needs nothing
else. On the laptop, in the certificate directory, with `REPO` set to your
checkout:

```sh
fugue bundle build $REPO/examples/lighting-bound.fugue \
  --venue $REPO/examples/venue-a.fugue \
  --deployment $REPO/examples/deployment-a.fugue \
  --asset-root $REPO/examples/assets \
  --package-root $REPO/lib \
  --version 1.0.0 --out show.fgb
```

This runs every check the node will run. If one fails, no bundle is written.

## 4. Deploy it

Every command takes the same connection options, with the *node's* fingerprint:

```sh
NODE="foh.local:9443 --node foh --ca ca.pem --cert laptop.pem \
  --key laptop-key.pem --expect-spki $(cat foh.spki)"

fugue deploy $NODE --bundle show.fgb
```

(`zsh` does not split variables; use `${=NODE}` there.)

```text
receiving
verifying
preparing
switching
node: foh
runtime: running
current: lighting-bound 1.0.0 blake3:…
previous: none
```

The show is now running on the node, and keeps running when you disconnect. If
the node restarts, it starts the show again from its initial state.

```sh
fugue status $NODE      # what is running, and the last problem
fugue rollback $NODE    # go back to the show before this one
fugue stop $NODE        # stop; stays stopped after a restart
```

To change the show, edit it, build it with a new `--version` and deploy again.
The old show runs until the new one has been checked. Then there is a short gap
while the devices change hands. If the new show does not start, or fails in its
first two seconds, the node restarts the old one and `deploy` says why.

## If the node cannot be reached

A node behind NAT or a venue firewall can open the connection instead. In
`node.toml` replace `listen` with the laptop's address:

```toml
connect = "laptop.example:9444"
```

and tell each command to wait for it:

```sh
fugue status 0.0.0.0:9444 --listen --node foh --ca ca.pem --cert laptop.pem \
  --key laptop-key.pem --expect-spki $(cat foh.spki)
```

The node retries every few seconds, up to ten.

## Shows with native modules

A node must link the same native modules, at the same versions, as the host that
built the bundle. If your project has its own host
([CLI.md](CLI.md) §8), run that program on both machines in place of `fugue`:
it has the same commands.

## When lights go out

The `release` setting in the deployment document decides what happens when a
show stops, fails or is replaced. `stop`, the default, sends zero to every sACN
universe the show used. `hold` sends nothing, so receivers keep the last look
for as long as they choose to. Audio stops either way.

Neither is a safety system. If the node loses power or the network fails,
nothing is sent. Do not rely on Fugue to make anything safe.

## When something goes wrong

Failures have a code. `fugue status` keeps the last one until the next
successful change. [DISTRIBUTED.md](DISTRIBUTED.md) §16 lists them all; these
are the likely ones.

| Code | What to do |
|---|---|
| `E_DEPLOY_DISCONNECT` | Nothing answered. Check the address, that the node runs, and that UDP 9443 is open. |
| `E_DEPLOY_TLS` | A certificate is expired or from another authority. Check both clocks. |
| `E_DEPLOY_IDENTITY` | A fingerprint or node name does not match. Compare `[[peer]]` and `--expect-spki` with the `.spki` files. Restart the node after changing its file. |
| `E_DEPLOY_FORBIDDEN` | Your role does not allow this command. |
| `E_DEPLOY_BUSY` | Another command is still running, or its sender vanished in the last few seconds. |
| `E_BUNDLE_RUNTIME`, `E_BUNDLE_NATIVE_*` | The node runs a different `fugue` or host program. |
| `E_DEPLOY_START` | The new show failed; the message says where. The old show is running again if there was one. |
| `E_DEPLOY_DISCONNECT_SWITCH` | The connection dropped during the switch. Run `fugue status` to see which show is running. |
| `E_DEPLOY_ROLLBACK` | Neither show would start. Fix the problem and deploy, or `fugue stop`. |
| `E_DEPLOY_STORAGE` | The node cannot use its data directory: a full disk, permissions or damage. Deploying a bundle again replaces a damaged copy. |
