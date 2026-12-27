# Trove

A small personal server: todos with a week view, notes, habits, Wake-on-LAN and
export/restore. One Rust binary with the Svelte interface built in, SQLite for
data.

## Develop

    nix develop
    (cd web && npm ci && npm run build)   # once, before Rust can compile
    cargo test && cargo clippy --all-targets
    cargo run                             # http://127.0.0.1:8080, data in ./data
    (cd web && npm run dev)               # interface with live reload

## Deploy

    deploy/deploy.sh                      # build and copy to the server
    s7/ssh.sh 'sudo sh trove-app/setup.sh'

## Security

There is no login. The server listens on localhost only and `tailscale serve`
publishes it, so **anyone on your tailnet can read and change everything**.
Never enable Tailscale Funnel for it.

## Layout

Each feature is one module in `src/` (schema and routes) plus one view in
`web/src/views/`. To add one, list its `MODULE` in `src/main.rs` and its view in
`web/src/App.svelte`.

`data/backups/` holds daily snapshots. They sit on the same disk as the database,
so they protect against mistakes, not against losing the device: export now and
then.

The server itself: `s7/` installs postmarketOS on a Galaxy S7 edge.
