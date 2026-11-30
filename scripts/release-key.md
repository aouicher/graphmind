# Release signing key

Each release publishes `SHA256SUMS`, the SHA-256 of every asset. When the repository secret
`RELEASE_SIGNING_KEY` is set, the release CI (job `release-assets`, step "Sign SHA256SUMS") also
publishes `SHA256SUMS.sig`: the raw 64-byte Ed25519 signature of `SHA256SUMS`.

The desktop app and `graphmind update` check that signature against the public key built into
graphmind (`RELEASE_PUBLIC_KEY_HEX` in `crates/graphmind-config/src/releases.rs`) before trusting
`SHA256SUMS`, and refuse the download when `SHA256SUMS.sig` is missing or doesn't verify. While
that constant is empty, the signature is not checked.

The private key never leaves the owner's machine, 1Password and the GitHub secret.

## Set up the key (once)

The commands need OpenSSL 3 or newer. The `openssl` that ships with macOS is LibreSSL, which can't
generate Ed25519 keys: on macOS use Homebrew's (`brew install openssl@3`, then
`export PATH="$(brew --prefix openssl@3)/bin:$PATH"`). Check with `openssl version`.

1. Generate the key pair, in a folder outside any git checkout:

   ```sh
   umask 077
   openssl genpkey -algorithm ED25519 -out release-signing.pem
   openssl pkey -in release-signing.pem -pubout -out release-signing.pub.pem
   ```

2. Print the public key as 64 hex characters:

   ```sh
   openssl pkey -in release-signing.pem -pubout -outform DER | tail -c 32 | xxd -p -c 32
   ```

3. Store `release-signing.pem` (the private key) in 1Password.

4. Add it as the repository secret `RELEASE_SIGNING_KEY`, in the GitHub UI (Settings → Secrets and
   variables → Actions) or with:

   ```sh
   gh secret set RELEASE_SIGNING_KEY --repo aouicher/graphmind < release-signing.pem
   ```

5. Delete the local copy of `release-signing.pem` (keep `release-signing.pub.pem`).

6. In a one-line PR, set `RELEASE_PUBLIC_KEY_HEX` to the hex from step 2.

7. Publish a release. Its `SHA256SUMS.sig` is signed, and graphmind built from it checks the
   signature of every later release it downloads. Check it with `scripts/smoke-release.sh`, which
   expects a 64-byte `SHA256SUMS.sig` when the release has one.

Set the secret before merging the PR of step 6: a release that embeds the key but was published
without `SHA256SUMS.sig` can still be installed, but the next update from it is refused until a
signed release exists.

## Verify a release by hand

```sh
gh release download vX.Y.Z --repo aouicher/graphmind -p SHA256SUMS -p SHA256SUMS.sig -p graphmind-cli-macos-arm64
openssl pkeyutl -verify -pubin -inkey release-signing.pub.pem -rawin -in SHA256SUMS -sigfile SHA256SUMS.sig
shasum -a 256 -c SHA256SUMS --ignore-missing
```

`openssl pkeyutl -verify` prints `Signature Verified Successfully` for a good signature.

`scripts/install.sh` checks `SHA256SUMS` only: it can't verify Ed25519 portably (macOS ships
LibreSSL), so it does not check `SHA256SUMS.sig`.

## Rotate the key

graphmind trusts one public key, built in. To rotate:

1. Generate a new key pair as above and replace the `RELEASE_SIGNING_KEY` secret.
2. In the same PR, set `RELEASE_PUBLIC_KEY_HEX` to the new public key, then publish a release.

Limitation: installed versions keep trusting the old key and refuse every release signed with the
new one. `graphmind update` from such a version fails: reinstall with the install script or
Homebrew. The desktop app refuses to download the CLI until it has updated itself (its own updater
uses a separate signature). If the old private key leaked, old versions accept releases signed
with it until they are replaced.
