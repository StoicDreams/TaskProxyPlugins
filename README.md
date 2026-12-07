# Task Proxy Plugins

Plugins for [Task Proxy](https://www.taskproxy.com), and the Rust kit for writing them.

| Plugin | What it does |
|---|---|
| [Jira](plugins/jira) | Jira Cloud without leaving Task Proxy: your issues, each issue with its parents through Views you design, new issues, and a branch for each issue. |
| [GitHub](plugins/github) | The project's GitHub repositories without leaving Task Proxy: issues and pull requests with their reviews, Actions runs and their logs, releases, a branch for each issue, review comments beside each file's diff, and GitHub's notifications. |

Install them from Task Proxy's **Plugins** page.

## How plugins work

A plugin is a WebAssembly file with a `plugin.json` manifest. Task Proxy runs it with [Extism](https://extism.org), with no WASI, network, or file access of its own. Everything goes through Task Proxy, which refuses anything the manifest does not declare:

- **Hosts:** HTTPS requests only to the hosts in `permissions.hosts`, such as `*.atlassian.net`. No redirects.
- **Variables:** only the keys in `permissions.variables`. The user enters them in the Plugins panel (the puzzle piece button in the header), where they are saved encrypted for that plugin alone, for one project at a time, and a project variable of the same name takes their place. A plugin shows only in projects set up for it: those given its settings, or, for a plugin with no settings, those it was turned on for.
- **Storage:** the plugin's own encrypted data, and files under `.taskproxy/plugins/<id>/` in the open project, which a team shares through git.
- **Git:** `currentBranch` reads the branch, `remotes` lists the project's repos and their remotes, `createBranch` lets a button create a branch, and `commitMessage` lets a button add a line to the commit message. A plugin never changes the repo on its own: Task Proxy runs host actions only when the user clicks.
- **AI:** `ai: ["write"]` lets a plugin ask the user's AI for a draft, such as a pull request's description, which it shows for the user to change.

Plugins never send HTML or scripts. They describe their screens as data (`sdk/src/ui.rs`: stacks, tables with sortable titles, values changed in place, forms, panels, dialogs, collapsible sections, markdown), which Task Proxy draws with its own components and sanitizes.

## Writing a plugin

Start with the [plugin spec](spec/README.md): how spec versions and compatibility work, [spec 0.1](spec/0.1.md) with everything a plugin can declare, export, call, and draw, and the [guidelines for plugin creators](spec/guidelines.md).

1. Copy `plugins/jira` as a starting point: a `cdylib` crate depending on `taskproxy-plugin-sdk`, with a `plugin.json`.
2. Implement `Plugin` (`render`, `action`, and optionally `branch_info`) and export it with `export_plugin!(MyPlugin)`.
3. List the spec versions it supports in `plugin.json`, as `"spec": ["0.1.0"]`, naming the lowest patch it needs, and keep `"apiVersion": 1` beside it for Task Proxy 0.1.121 and earlier.
4. Test it natively with a fake `Host`, as `plugins/jira/src/lib.rs` does in `testing::FakeHost`.
5. Run `pwsh ./scripts/build.ps1`, then in Task Proxy choose **Plugins → Install from folder** and pick `dist/<id>`.

```bash
cargo test                                            # Every crate's tests, natively
cargo clippy --all-targets                            # Lint
pwsh ./scripts/build.ps1                           # Build every plugin into dist/<id>
cargo run -p taskproxy-jira --example demo -- plugins/jira/demo   # The Jira screens for the website, as JSON
cargo run -p taskproxy-github --example demo -- plugins/github/demo   # The GitHub screens for the website, as JSON
```

## Publishing

Before every commit, run `pwsh ./scripts/publish.ps1`. It formats the code, gives each plugin that changed a new version, lints, runs the tests, builds every plugin, and writes the screens TaskProxyApp records the website's loops from into each plugin's `demo/` folder (`plugins/jira/demo/`, `plugins/github/demo/`). It never changes TaskProxyApp, so a plugin release needs no app release. `-Version minor` or `major` picks the version part, and `-SkipVersionBump` leaves versions as they are.

Every push to `main` runs `.github/workflows/deploy.yml`: it tests, builds, signs both files of each plugin with the Task Proxy update key, and uploads them with `catalog.json` to `https://cdn.myfi.ws/apps/task-proxy/plugins/`. Task Proxy checks the signatures, and that the signed manifest asks for exactly the permissions the catalog shows, before installing.

## License

Licensed under either of, at your option:

- the MIT License ([LICENSE-MIT](LICENSE-MIT))
- the Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))

Unless you say otherwise, any contribution you submit for inclusion in this work, as defined in the Apache-2.0 license, is dual licensed as above, without any additional terms or conditions.
