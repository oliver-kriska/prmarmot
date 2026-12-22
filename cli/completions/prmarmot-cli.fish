# fish completion for prmarmot-cli
#
# Install:
#   prmarmot-cli completions fish > ~/.config/fish/completions/prmarmot-cli.fish

set -l commands mine authored review reviews all all-open pr report watch auth skill completions help
set -l boards mine authored review reviews all all-open
set -l views $boards watch

# `--until` takes a comma-separated list: offer each condition after the
# ones already typed.
function __prmarmot_cli_conditions
    set -l token (string replace -r -- '^--until=' '' (commandline -ct))
    set -l typed (string match -r -- '^.*,' $token)
    for condition in ci-pass approved mergeable merged
        printf '%s%s\n' "$typed" $condition
    end
end

# True when the command, the first argument, is one of $argv. Unlike
# __fish_seen_subcommand_from it ignores later words, such as the `all` in
# `skill install --agent all`.
function __prmarmot_cli_command
    set -l words (commandline -opc)
    test (count $words) -ge 2; and contains -- $words[2] $argv
end

# True for `watch` before any other argument: where `mine` or `review` may go.
function __prmarmot_cli_watch_view_expected
    set -l words (commandline -opc)
    test (count $words) -eq 2; and test "$words[2]" = watch
end

complete -c prmarmot-cli -f

# Commands
complete -c prmarmot-cli -n "not __fish_seen_subcommand_from $commands" -s V -l version -d 'Show the version'
complete -c prmarmot-cli -n "not __fish_seen_subcommand_from $commands" -a mine -d 'PRs you authored (My PRs)'
complete -c prmarmot-cli -n "not __fish_seen_subcommand_from $commands" -a review -d 'PRs waiting for your review'
complete -c prmarmot-cli -n "not __fish_seen_subcommand_from $commands" -a all -d 'Every open PR in one repository (needs --repo)'
complete -c prmarmot-cli -n "not __fish_seen_subcommand_from $commands" -a pr -d 'One pull request in full (OWNER/NAME#N or URL)'
complete -c prmarmot-cli -n "not __fish_seen_subcommand_from $commands" -a report -d 'Standup Markdown since a moment: merged, opened, still needs you'
complete -c prmarmot-cli -n "not __fish_seen_subcommand_from $commands" -a watch -d 'Print what changes, one event per line'
complete -c prmarmot-cli -n "not __fish_seen_subcommand_from $commands" -a auth -d 'Sign in to GitHub without the gh CLI'
complete -c prmarmot-cli -n "not __fish_seen_subcommand_from $commands" -a skill -d 'Print or install the coding-agent skill'
complete -c prmarmot-cli -n "not __fish_seen_subcommand_from $commands" -a completions -d 'Print a shell completion script'
complete -c prmarmot-cli -n "not __fish_seen_subcommand_from $commands" -a help -d 'Show help'
complete -c prmarmot-cli -s h -l help -d 'Show help'

# mine, review, all, and watch
complete -c prmarmot-cli -n "__prmarmot_cli_command $views" -l repo -x -d 'One repository (OWNER/NAME)'
complete -c prmarmot-cli -n "__prmarmot_cli_command mine authored review reviews watch" -l all-repos -d 'Every repository involving you'
complete -c prmarmot-cli -n "__fish_seen_subcommand_from mine authored watch; and not __fish_seen_subcommand_from review reviews" -l authored -d 'With --all-repos: only PRs you authored'
complete -c prmarmot-cli -n "__prmarmot_cli_command $views" -l json -d 'JSON output'
complete -c prmarmot-cli -n "__prmarmot_cli_command $views" -l watched -d 'Only PRs you watch in PR Marmot'
complete -c prmarmot-cli -n "__prmarmot_cli_command $views" -l snoozed -d 'Include snoozed PRs'
complete -c prmarmot-cli -n "__prmarmot_cli_command $views" -l no-color -d 'Plain text'
complete -c prmarmot-cli -n "__prmarmot_cli_command $views" -l host -x -d 'GitHub host (github.com or an Enterprise Server host)'
complete -c prmarmot-cli -n "__prmarmot_cli_command $views" -l auth -x -a 'auto gh device token' -d 'How to get a token'

# mine, review, and all
complete -c prmarmot-cli -n "__prmarmot_cli_command $boards" -s f -l format -x -a 'table markdown json' -d 'Output format'
complete -c prmarmot-cli -n "__prmarmot_cli_command $boards" -l changed -d 'Only PRs changed since you last looked'
complete -c prmarmot-cli -n "__prmarmot_cli_command $boards" -l stale -d 'Only PRs that have waited too long for a reviewer'
complete -c prmarmot-cli -n "__prmarmot_cli_command $boards" -l agent -d 'Only PRs opened by a coding agent or bot'
complete -c prmarmot-cli -n "__prmarmot_cli_command $boards" -l no-agent -d 'Only PRs a person opened'
complete -c prmarmot-cli -n "__prmarmot_cli_command $boards" -l filter -x -a 'label: author: repo: is:stale is:agent is:human is:draft is:conflict state:approved state:changes state:commented state:waiting state:none ci:pass ci:fail ci:running ci:none ci:hidden' -d 'Only PRs matching a search query'
complete -c prmarmot-cli -n "__prmarmot_cli_command review reviews" -l sort -x -a 'wait updated smallest' -d 'Longest wait, most recently updated or smallest change first'
complete -c prmarmot-cli -n "__prmarmot_cli_command mine authored all all-open" -l sort -x -a 'wait updated' -d 'Longest wait or most recently updated first'
complete -c prmarmot-cli -n "__prmarmot_cli_command $boards" -l pages -x -a '1 2 3 4 5' -d 'Result pages to load per queue'

# pr
complete -c prmarmot-cli -n "__prmarmot_cli_command pr" -s f -l format -x -a 'table markdown json' -d 'Output format'
complete -c prmarmot-cli -n "__prmarmot_cli_command pr" -l json -d 'JSON output'
complete -c prmarmot-cli -n "__prmarmot_cli_command pr" -l no-color -d 'Plain text'
complete -c prmarmot-cli -n "__prmarmot_cli_command pr" -l host -x -d 'GitHub host (github.com or an Enterprise Server host)'
complete -c prmarmot-cli -n "__prmarmot_cli_command pr" -l auth -x -a 'auto gh device token' -d 'How to get a token'

# report
complete -c prmarmot-cli -n "__prmarmot_cli_command report" -l since -x -a '12h 1d 3d 1w 2w' -d 'How far back: 12h, 3d, 1w, or a date'
complete -c prmarmot-cli -n "__prmarmot_cli_command report" -l repo -x -d 'One repository (OWNER/NAME)'
complete -c prmarmot-cli -n "__prmarmot_cli_command report" -l all-repos -d 'Every repository'
complete -c prmarmot-cli -n "__prmarmot_cli_command report" -s f -l format -x -a 'table markdown json' -d 'Output format'
complete -c prmarmot-cli -n "__prmarmot_cli_command report" -l json -d 'JSON output'
complete -c prmarmot-cli -n "__prmarmot_cli_command report" -l no-color -d 'Plain text'
complete -c prmarmot-cli -n "__prmarmot_cli_command report" -l host -x -d 'GitHub host (github.com or an Enterprise Server host)'
complete -c prmarmot-cli -n "__prmarmot_cli_command report" -l auth -x -a 'auto gh device token' -d 'How to get a token'

# watch
complete -c prmarmot-cli -n __prmarmot_cli_watch_view_expected -a 'mine review' -d 'View to watch'
complete -c prmarmot-cli -n "__fish_seen_subcommand_from watch" -s f -l format -x -a 'text json' -d 'Output format'
complete -c prmarmot-cli -n "__fish_seen_subcommand_from watch" -l interval -x -d 'Poll interval in seconds, at least 30'
complete -c prmarmot-cli -n "__fish_seen_subcommand_from watch" -l events -x -d 'Exit after N change events'
complete -c prmarmot-cli -n "__fish_seen_subcommand_from watch; and not __fish_seen_subcommand_from review reviews" -l pr -x -d 'One pull request (OWNER/NAME#N or URL)'
complete -c prmarmot-cli -n "__fish_seen_subcommand_from watch; and not __fish_seen_subcommand_from review reviews" -l until -x -a '(__prmarmot_cli_conditions)' -d 'Stop once the PR reaches a condition'
complete -c prmarmot-cli -n "__fish_seen_subcommand_from watch; and not __fish_seen_subcommand_from review reviews" -l timeout -x -a '90s 5m 30m 1h 2h' -d 'Give up after a duration'

# auth
complete -c prmarmot-cli -n "__fish_seen_subcommand_from auth; and not __fish_seen_subcommand_from login status logout" -a 'login status logout' -d 'Auth action'
complete -c prmarmot-cli -n "__fish_seen_subcommand_from auth" -l host -x -d 'GitHub host'
complete -c prmarmot-cli -n "__fish_seen_subcommand_from auth" -l client-id -x -d 'OAuth client ID for that host'
complete -c prmarmot-cli -n "__fish_seen_subcommand_from login" -l with-token -d 'Read a personal access token from standard input'
complete -c prmarmot-cli -n "__fish_seen_subcommand_from logout" -l yes -d 'Remove without asking'

# skill
complete -c prmarmot-cli -n "__fish_seen_subcommand_from skill; and not __fish_seen_subcommand_from install" -a install -d 'Install as a user-level skill'
complete -c prmarmot-cli -n "__fish_seen_subcommand_from install" -l agent -x -a 'claude agents all' -d 'Which agents read the skill'
complete -c prmarmot-cli -n "__fish_seen_subcommand_from install" -l dir -x -a '(__fish_complete_directories)' -d 'Any other skills directory'
complete -c prmarmot-cli -n "__fish_seen_subcommand_from install" -l force -d 'Replace a copy that differs or is a symlink'

# completions
complete -c prmarmot-cli -n "__fish_seen_subcommand_from completions; and not __fish_seen_subcommand_from bash zsh fish" -a 'bash zsh fish' -d Shell
