# Language packs

Each folder holds one `pack.json`: which language server Task Proxy's Files editor starts for which files, and the
steps that install or update the server. A pack is a description, not code, and names a program, never a shell line.
Task Proxy checks each pack's signature before using it (`services/languages.rs` in TaskProxyApp).

A pack's `needs` lists what its install steps need first, such as rustup or the .NET SDK: each a `command` found as
the server's is (the user's PATH, then `paths`), with `check` arguments it must answer well and, optionally, an
`expect` pattern a line of that answer must match (a version), and `install` steps for each OS. While one is missing,
the Languages tab says so and offers its steps before the pack's own, so a computer without them is asked whether to
install them rather than failing with a command that isn't found.

`scripts/build.ps1 -Sign -Catalog` signs each pack and writes `dist/languages/catalog.json`, which CI publishes to
`https://cdn.myfi.ws/apps/task-proxy/languages/`. `scripts/publish.ps1` gives a changed pack a new version, as it does plugins.
