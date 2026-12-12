# Task Proxy Plugins

Plugins for [Task Proxy](https://www.taskproxy.com), and the Rust kit for writing them.

| Plugin | What it does |
|---|---|
| [Jira](plugins/jira) | Jira Cloud without leaving Task Proxy: your issues, each issue with its parents through Views you design, new issues, and a branch for each issue. |
| [GitHub](plugins/github) | The project's GitHub repositories without leaving Task Proxy: issues and pull requests with their reviews, Actions runs and their logs, releases (made from Task Proxy's Release tab too), a branch for each issue, review comments beside each file's diff, and GitHub's notifications. |
| [Azure DevOps](plugins/azure-devops) | Azure DevOps without leaving Task Proxy: your Azure Boards work items with their assignee, estimates and story points changed in place, the team's sprint board with cards moved between columns, commits linked to them as AB#123 with a comment once pushed, the project's open pull requests and opening one from Git Across Repos, and its pipeline runs. |
| [GitLab](plugins/gitlab) | GitLab without leaving Task Proxy (gitlab.com, or your own GitLab named in its Server setting, with Task Proxy supporting spec 0.1.7): issues filtered by labels, milestone and state, each opened beside the list with its comments and images, edited in place, and new ones made for the branch checked out; commits linked to them as #12 with a note once pushed (and closed, if chosen); merge requests with their changes and threads beside the lines, comments, merging once the pipeline passes, a title and description drafted by AI, those waiting on your review approved in place, and opening one from Git Across Repos; pipelines with each job's state, a failed job's log with where it failed first, and a job or pipeline retried; and releases made with the notes written in Task Proxy's Release tab. |
| [TeamDynamix](plugins/teamdynamix) | TeamDynamix tickets without leaving Task Proxy (on your organization's own TeamDynamix, named in its Server setting, which this plugin needs; Task Proxy supporting spec 0.1.7): the open tickets you're responsible for (everyone's when signed in with a BEID and web services key), each opened beside the list with its feed, a comment box, its status changed in place, and the header's timer started on it; commits linked to tickets as `TDX#12345`, a convention of this plugin's since TeamDynamix doesn't link commits itself, with a note in the ticket's feed once pushed (and its status moved, if chosen); time from the header's timer logged as a feed comment ("Spent 1h 30m: ..."), not a TeamDynamix time entry, so the remaining estimate is left as it is. |

Install them from Task Proxy's **Plugins** page.

Beside the plugins, this repository publishes **language packs** (`languages/<id>/pack.json`, which language server Task Proxy's Files editor starts for which files, see [languages/README.md](languages/README.md)) and **theme packages** (`themes/<id>/package.json`, themes for Task Proxy's Theme tool in new categories or its own, see [themes/README.md](themes/README.md)). Both are signed data, not code, each listed in a catalog of its own.

## How plugins work

A plugin is a WebAssembly file with a `plugin.json` manifest. Task Proxy runs it with [Extism](https://extism.org), with no WASI, network, or file access of its own. Everything goes through Task Proxy, which refuses anything the manifest does not declare:

- **Hosts:** HTTPS requests only to the hosts in `permissions.hosts`, such as `*.atlassian.net`, and to a server of the user's own that one of the plugin's settings names, such as a company's GitLab. A redirect is followed only when the plugin asks for it, as to where a download is kept, and what the plugin sent never goes on to that address.
- **Variables:** only the keys in `permissions.variables`. The user enters them in the Plugins panel (the puzzle piece button in the header), where they are saved encrypted for that plugin alone, for one project at a time, and a project variable of the same name takes their place. A plugin shows only in projects set up for it: those given its settings, or, for a plugin with no settings, those it was turned on for.
- **Storage:** the plugin's own encrypted data, and files under `.taskproxy/plugins/<id>/` in the open project, which a team shares through git.
- **Git:** `currentBranch` reads the branch, `remotes` lists the project's repos and their remotes, `createBranch` lets a button create a branch, and `commitMessage` lets a button add a line to the commit message. A plugin never changes the repo on its own: Task Proxy runs host actions only when the user clicks.
- **AI:** `ai: ["write"]` lets a plugin ask the user's AI for a draft, such as a pull request's description, which it shows for the user to change.

Plugins never send HTML or scripts. They describe their screens as data (`sdk/src/ui.rs`: stacks, tables with sortable titles, values changed in place, forms, panels, dialogs, collapsible sections, markdown), which Task Proxy draws with its own components and sanitizes.

## Writing a plugin

Start with the [plugin spec](spec/README.md): how spec versions and compatibility work, [spec 0.1](spec/0.1.md) with everything a plugin can declare, export, call, and draw, and the [guidelines for plugin creators](spec/guidelines.md).

1. Copy `plugins/jira` as a starting point: a `cdylib` crate depending on `taskproxy-plugin-sdk`, with a `plugin.json`.
2. Implement `Plugin` (`render`, `action`, and whichever of the others its manifest contributes, such as `branch_info`) and export it with `export_plugin!(MyPlugin)`.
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

Before every commit, run `pwsh ./scripts/publish.ps1`. It formats the code, gives each plugin, language pack and theme package that changed a new version, lints, runs the tests (with `taskproxy-theme-check`, which refuses a theme that doesn't read well with Fabric UI), builds every plugin, checks every language pack and theme package, and writes the screens TaskProxyApp records the website's loops from into each plugin's `demo/` folder (`plugins/jira/demo/`, `plugins/github/demo/`). It never changes TaskProxyApp, so a plugin release needs no app release. `-Version minor` or `major` picks the version part, and `-SkipVersionBump` leaves versions as they are.

Every push to `main` runs `.github/workflows/deploy.yml`: it tests, builds, signs both files of each plugin with the Task Proxy update key, and uploads them with `catalog.json` to `https://cdn.myfi.ws/apps/task-proxy/plugins/`. Language packs and theme packages are signed and uploaded the same way, with their own catalogs, to `https://cdn.myfi.ws/apps/task-proxy/languages/` and `https://cdn.myfi.ws/apps/task-proxy/themes/`. Task Proxy checks the signatures, and that the signed manifest asks for exactly the permissions the catalog shows, before installing.

## Documentation

This repository's documentation is a set of [Task Proxy](https://www.taskproxy.com) pages in `.taskproxy/pages`, Markdown files you can read here too. Open the repository in Task Proxy to read them with their scripts ready to run.

## License

Licensed under either of, at your option:

- the MIT License ([LICENSE-MIT](LICENSE-MIT))
- the Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))

Unless you say otherwise, any contribution you submit for inclusion in this work, as defined in the Apache-2.0 license, is dual licensed as above, without any additional terms or conditions.
