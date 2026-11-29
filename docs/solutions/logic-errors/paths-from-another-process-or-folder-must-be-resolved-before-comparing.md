---
title: Paths from another process or another folder must be resolved before they are compared
date: 2026-11-29
category: logic-errors
module: peer check, disk cleanup, data protection, jazari command check (peer.rs, clean.rs, act.rs, context.rs)
problem_type: logic_error
component: paths
symptoms:
  - "A message from the dashboard reached the session marked as not confirmed: its hook couldn't check this dashboard's process"
  - "The check passed from a shell in the project folder, but failed inside the hook"
  - "A folder in use could look unused to the disk cleanup when the folder is reached through a link"
  - "An edit or a shell command could write to ~/.jazari through `..` or a linked folder without the approval question"
root_cause: wrong_api
resolution_type: code_fix
severity: high
tags: [paths, canonicalize, symlink, sysinfo, macos, hooks, cwd, peer-check, cleanup]
---

# Paths from another process or another folder must be resolved before they are compared

## Problem

A message from the dashboard reached the session marked as "not confirmed", so Claude did not
follow it. The hook checks that the process holding the message runs the same jazari binary. The
check failed only inside the hook. From a shell in the project folder, the same check passed.

## Cause

On macOS, sysinfo's `Process::exe()` gives the path that the process was started with. That path
can be relative. `cargo run` starts the binary as `target/debug/jazari`, and `./jazari` gives
`./jazari`. The hook called `canonicalize()` on that path. A relative path resolves against the
folder of the process that resolves it. The hook runs in the session's folder (`/tmp/jazari-test`
in the test). So the file was not found, and the check failed. A shell in the project folder found
the file, which is why the check passed there.

On Linux, sysinfo reads `/proc/<pid>/exe`, which is always absolute. So the bug was only on macOS.

## The general rule

A path is text. Two different texts can name the same place, and one text can name different places.
Before a path is compared or opened, check these points:

1. **Relative to which folder?** A relative path can come from another process, a hook input or a
   shell command. Resolve it against the folder where it was used. That folder is the other
   process's folder, or `cwd` in the hook input. It is not the folder of the current process.
2. **Two names for one folder.** `/tmp` and `/private/tmp` on macOS are one folder. So is a folder
   reached through a symlink. The kernel gives a process's working folder with links resolved.
   But Claude Code's `cwd` and the paths in jazari's store can keep the link. Compare both forms: the
   path as given and the path from `canonicalize()`.
3. **`..` in the path.** `Path::starts_with` compares components, so `~/x/../.jazari/a` does not
   start with `~/.jazari`. Remove `.` and `..` first. Node, which runs Claude Code's file tools,
   removes them before it touches the disk, so do the same.
4. **A file that does not exist yet.** `canonicalize()` fails for a new file. Resolve the deepest
   folder that exists, then add the rest of the path.

## Fixes

| Place | What was wrong | Fix |
|---|---|---|
| `peer::identity` | It took sysinfo's relative path and resolved it in the hook's folder. | On macOS it asks the kernel (`proc_pidpath`), which gives an absolute path. A relative path is never used. |
| `clean.rs`: `is_live`, `in_use`, `live_under` | It compared session and process folders with the candidate folder as plain text. | `names()` gives each path as given and with links resolved. A folder is in use under either name. |
| `act::hook_check` (Write and Edit) | It compared `file_path` as text with the data folder. | `resolved()` makes the path relative to `cwd`, removes `.` and `..`, then resolves links. `in_data()` compares the result with both forms of the data folder. |
| `act::command_check` (Bash) | It found the data folder only by its name in the command text. | `leads_into()` also resolves each path word (`~/`, relative paths, `VAR=path`, `--flag=path`) and checks it with `in_data()`. |
| `context::is_this_jazari` | It resolved `./jazari` in a command against the hook's folder. | `Me` carries `cwd` from the hook input, and relative paths are resolved against it. |

## Tests that guard this

- `peer::tests::a_process_started_with_a_relative_path_has_its_absolute_executable`: starts
  `./sleep` from `/bin`, and expects `/bin/sleep`.
- `clean::tests::a_folder_in_use_is_found_through_a_linked_folder`
- `act::tests::a_path_is_resolved_through_links_and_dots` and
  `act::tests::edits_to_jazari_files_ask_and_others_dont`
- `context::tests::only_a_quoted_heredoc_handoff_counts_as_the_handoff`, which also checks the
  relative path case.

## Limits

The Bash check reads the command text. It cannot follow a path that is built at run time, for
example from `$VAR`, a glob or command output. In that case only the name `.jazari` in the text
still counts. The check is there to ask the user. It is not a sandbox.

## How to find this bug elsewhere

Search for `.exe()`, `.cwd()`, `canonicalize(`, `starts_with(` on paths, and `current_dir()` in
code that a hook runs. For each one, answer the four questions in "The general rule".
