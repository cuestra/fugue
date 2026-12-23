#!/usr/bin/env bash
# Install fugue-lang from crates.io in a clean directory and verify that the
# installed binary can resolve bundled source packages without a checkout.
set -euo pipefail

version="${1:?usage: scripts/smoke-install.sh VERSION}"
root="$(mktemp -d)"
trap 'rm -rf "$root"' EXIT

install_dir="$root/install"
attempt=1
until cargo install --locked --version "$version" --root "$install_dir" fugue-lang; do
  if [ "$attempt" -ge 8 ]; then
    echo "failed to install fugue-lang $version from crates.io" >&2
    exit 1
  fi
  attempt=$((attempt + 1))
  sleep 20
done

bin="$install_dir/bin/fugue"
test -x "$bin"
version_output="$("$bin" --version)"
test "$version_output" = "fugue $version"

cat > "$root/show.fugue" <<'FUGUE'
import presence;

node foh;

@foh signal sensor: Signal<F64> = 0.0;
@foh let room = presence::Presence {
    sensor: sensor;
    threshold: 0.5;
    hold: 500ms;
    initially_present: false;
};

test "bundled packages load without a checkout" {
    true
}
FUGUE

(
  cd "$root"
  "$bin" check show.fugue
  "$bin" test show.fugue | tee test.out
  grep -q "1 passed, 0 failed" test.out
  "$bin" run show.fugue --input sensor=1.0 --virtual
)

echo "smoke-install: fugue $version ok"
