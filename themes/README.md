# Theme packages

Each folder holds one `package.json`: themes for Task Proxy's Theme tool, in new categories of their own, in Task
Proxy's own categories, or both. A package is data, not code. Task Proxy checks each package's signature before it
installs one, and offers only the themes that read well (`Theme::unreadable` in Fabric UI): text, links, buttons and
headings all reach their contrast on every background they're drawn on.

`scripts/build.ps1 -Sign -Catalog` checks and signs each package and writes `dist/themes/catalog.json`, which CI
publishes to `https://cdn.myfi.ws/apps/task-proxy/themes/`. `scripts/publish.ps1` gives a changed package a new
version, as it does plugins, and runs `cargo test -p taskproxy-theme-check`, which makes every theme with Fabric UI and
refuses one that doesn't read well.

## The format

```json
{
  "id": "arcade",
  "name": "Arcade",
  "version": "1.0.0",
  "description": "Themes from the arcade halls and home games of the 8- and 16-bit years.",
  "credits": [{ "name": "A palette", "author": "Its author", "license": "MIT", "url": "https://example.com/palette" }],
  "categories": [{ "id": "arcade", "name": "Arcade" }],
  "themes": [
    {
      "id": "vector",
      "name": "Vector",
      "category": "arcade",
      "dark": true,
      "colors": {
        "background": "#05070d", "title": "#0b1a2a", "primary": "#39ff88", "secondary": "#1c2c3c",
        "tertiary": "#ff3df2", "active": "#39d0ff", "button": "#1f8f5a"
      },
      "look": {
        "headingFont": "tech", "headingCaps": true, "headingStyle": "glow", "mark": "crosshair",
        "texture": "grid", "segment": "neon", "glows": "both"
      }
    }
  ]
}
```

- **`id`**: the folder's name. It, and every category's and theme's `id`, starts with a lower case letter, is
  otherwise lower case letters, digits and dashes, and is at most 64 characters (`eight-bit`, not `8-bit`).
  **`version`**: `major.minor.patch`.
- **`credits`** (optional): whose work a theme is based on, with its licence, shown on the package's card. Every
  palette taken from someone else's work is credited, and only palettes whose licence allows it are used.
- **`categories`** (optional): new categories, each an `id` and a `name`. A package may add themes to Task Proxy's
  own categories without declaring them: `classic`, `colors`, `organic`, `electric`, `earth`, `sky`, `space` and
  `ocean`. A new category can't take one of those ids. Two packages that declare the same id share one tab, named
  as the first installed names it.
- **`themes`**: each with an `id` unique in the package (saved as `package.theme`, such as `arcade.vector`), a
  `name` no other theme here or in Task Proxy has, its `category` (one of Task Proxy's or one the package
  declares), whether it's `dark`, and its seven `colors` as `#rrggbb`:
  - `background`: the page.
  - `title`: the title bar and headers.
  - `primary`, `secondary`, `tertiary`: the theme's colours, for headings, groups and accents.
  - `active`: what's chosen or on.
  - `button`: buttons.
- **`look`** (optional, each part optional): how the theme draws beyond its colours, by Fabric UI's names.
  - `headingFont`: `rounded`, `geometric`, `serif`, `chiseled`, `hand`, `mono`, `tech`, `slab`, `humanist`,
    `poster` or `elegant` (the system's own fonts of that kind; none for the app's font).
  - `headingCaps`: headings in spaced capitals.
  - `headingStyle`: `plain`, `solid`, `gradient`, `glow`, `highlight` or `shadow`.
  - `mark`: a small picture beside headings: `diamond`, `cube`, `squiggle`, `rule`, `circle`, `triangle`, `star`,
    `sparkle`, `leaf`, `flower`, `sprout`, `bolt`, `chip`, `marker`, `burst`, `mountain`, `bean`, `quill`, `sun`,
    `tile`, `moon`, `cloud`, `stormcloud`, `wave`, `feather`, `planet`, `comet`, `drop`, `shell` or `crosshair`.
  - `texture`: a faint pattern behind panels: `noise`, `grid`, `blueprint`, `dots`, `halftone`, `iso`, `hatch`,
    `stripes`, `scan`, `waves`, `dunes`, `grain`, `topo`, `circuit`, `stars`, `bubbles`, `leaves`, `petals`,
    `confetti`, `rain`, `craters`, `streaks`, `tiles`, `hex`, `ruled` or `triangles`.
  - `segment`: how groups are framed: `plain`, `glass`, `carved`, `sketch`, `card`, `paper`, `neon`, `comic`,
    `organic`, `pill`, `angled`, `ruled` or `dashed`.
  - `glows`: soft lights behind the page: `none`, `top`, `bottom` or `both`.

A new category reads best with three light and three dark themes, as Task Proxy's own have, since the Theme tool
shows a category's light themes beside its dark ones.

## What a theme may be

Themes are inspired by genres, eras, places, materials and styles, never by a particular game, film, brand or
character: no names, logos, characters or art of anyone else's, and no name or description that suggests a link to
one ("Plumber", "Blue Hedgehog"). A palette that is someone else's published work is used only under its licence,
credited in `credits`.
