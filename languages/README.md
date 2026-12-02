# Language packs

Each folder holds one `pack.json`: which language server Task Proxy's Files editor starts for which files, and the
steps that install or update the server. A pack is a description, not code, and names a program, never a shell line.
Task Proxy checks each pack's signature before using it (`services/languages.rs` in TaskProxyApp).

`scripts/build.ps1 -Sign -Catalog` signs each pack and writes `dist/languages/catalog.json`, which CI publishes to
`https://cdn.myfi.ws/apps/task-proxy/languages/`. `scripts/publish.ps1` gives a changed pack a new version, as it does plugins.
