# Pumpkin Bedwars (4v4v4v4)

Hypixel-faithful 4v4v4v4 Bedwars minigame. All gameplay lives in this crate.
Upstream Pumpkin is only touched by a small opt-in hook.

## Run (Mac Studio, port 25566)

From a scratch directory (the server writes config and world files into cwd):

```bash
LTO=off cargo run --manifest-path /path/to/Pumpkin/Cargo.toml -p pumpkin -- --bedwars
```

Optional flags:

- `--bedwars-port 25566` (default when Bedwars is enabled and Java is still on 25565)
- `--bedwars-map dreamgrove`

Environment:

- `PUMPKIN_BEDWARS=1`
- `PUMPKIN_BEDWARS_PORT=25566`
- `PUMPKIN_BEDWARS_MAP=eastwood`

Or write `bedwars.toml` next to the server:

```toml
enabled = true
port = 25566
map = "dreamgrove"
maps_dir = "bedwars-maps"
bot_fill = "fill"
bot_difficulty = "normal"
```

Connect a Java client to `localhost:25566` (offline mode). Then:

```
/bw start
/bw map eastwood
/bw bots fill hard
/bw team red
/bw status
/bw stop
```

Bots fill empty 4v4v4v4 slots by default.

## Hypixel maps

Fetch authentic 1.8.9 Anvil worlds from [Odsodium/Hypixel-Bedwars-Maps](https://github.com/Odsodium/Hypixel-Bedwars-Maps):

```bash
LTO=off cargo run --manifest-path /path/to/Pumpkin/Cargo.toml -p pumpkin-bedwars --bin bedwars-fetch-maps -- bedwars-maps
```

That extracts `4v4v4v4 and 3v3v3v3/` maps (Dreamgrove, Eastwood, Lectus, Aquarium, and others) into `bedwars-maps/<name>/` with a `map.toml` beside each world. Offline, bundled layouts for Dreamgrove, Eastwood, Lectus, and Aquarium are used, plus a compact builtin arena for tests (`/bw map builtin`).

## Headless bot matches

`bedwars-sim` runs a full 16-bot 4v4v4v4 match to a winner or the 50:00 Game End timer:

```bash
LTO=off cargo run --manifest-path /path/to/Pumpkin/Cargo.toml -p pumpkin-bedwars --bin bedwars-sim -- --map dreamgrove --maps-dir bedwars-maps --seed 1 --difficulty normal
```

Flags: `--map`, `--maps-dir`, `--seed`, `--difficulty`, `--max-ticks`.

## Tests

```bash
LTO=off cargo test -p pumpkin-bedwars -- --nocapture
LTO=off cargo clippy -p pumpkin-bedwars --all-targets
```
