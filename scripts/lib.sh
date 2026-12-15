export RUSTUP_AUTO_INSTALL=0
export CARGO_TERM_COLOR=never
unset FIPE_BLESS

cargo_ci() { cargo +1.98.1 "$@"; }
identity() {
    rustc +1.98.1 -Vv
    cargo_ci -V
    if [ -n "${CI_EXPECTED_HOST:-}" ]; then
        host=$(rustc +1.98.1 -Vv | sed -n 's/^host: //p')
        if [ "$host" != "$CI_EXPECTED_HOST" ]; then
            echo "expected host $CI_EXPECTED_HOST, found $host" >&2
            exit 1
        fi
    fi
}
# Native test helpers invoke offline Cargo in the outer target directory.
fetch() { cargo_ci fetch --locked; }

rule_printed=
rule() {
    printf 'See Documentation/development.md#%s\n' "$1"
    rule_printed=1
}

# Independent workspaces built from copies of their manifest templates.
version_fixtures=(tests/fixtures/{custom,env,lifecycle,time}-host
                  adaptor/host/ffi/examples/linked-provider)
