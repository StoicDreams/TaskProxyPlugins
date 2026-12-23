---
id: "j1comment5s"
type: "solution"
name: "Box each Jira comment, show mentions as tags, and send text as typed"
tags:
  - "status:in-review"
  - "problem:jira-comments-run-together-and-some-text-changes-when-it-s-sent"
order: "zzY2"
created: "2026-12-23T19:00:00Z"
updated: "2026-12-23T19:00:00Z"
---

## Summary

Each comment is in a box headed by its author and date, which the author's name closes and opens. Mentions show as tags with their @. Underscores inside a name, and stars beside a space, are sent as typed. Mentions and status labels stay as they were when a description is edited.

## Testing

1. Open an issue with several comments: each is in its own box, and mentions are tags.
2. Add a comment with `client_group_statuses` in it, without backticks: Jira shows it whole.
3. Edit a description with a mention and a status label: both are still there in Jira.
