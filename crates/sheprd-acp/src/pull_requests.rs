//! The pull requests a finished tool call worked on, read from the command
//! it ran and what that printed: `gh pr` commands that change a pull
//! request, `gh api` writes to one, and `git push`; and those it only read,
//! with `gh pr view`, `diff`, `checks`, or `checkout`, or a `gh api` `GET`
//! of one. Commands that name many, such as `gh pr list`, name none.
//!
//! The command is read whole from the call's input when the session kept
//! it, else from its title, and split the way a shell would only as far as
//! quotes and command separators go; anything subtler is left unread, as a
//! missed pull request costs less than a wrong one. Each pull request a
//! command names gets that command's actions alone, and one a call both
//! read and changed keeps only the change. Only github.com addresses are
//! kept, through [`PullRequest::new`]; a command aimed at another host
//! names none.
//!
//! A read that gives a bare number, or prints one, means the repository of
//! the folder it ran in, which the caller looks up: the call's own folder,
//! or where a plain `cd` before it led. A folder this cannot follow names
//! no repository.

mod printed;

use std::path::{Path, PathBuf};

use sheprd_chat_protocol::{
    PullRequest, PullRequestAction as Action, Tool, ToolContent, ToolKind, ToolStatus,
};

use printed::Prints;

/// Pull requests one call may name; the rest are left out.
pub(crate) const MAX_FOUND: usize = 8;
/// The bytes of a command read, and of each text a call printed.
const MAX_COMMAND: usize = 16 * 1024;
const MAX_OUTPUT: usize = 64 * 1024;
const HOST: &str = "https://github.com/";

/// What one command of a call did, and the pull request its arguments
/// name, if they name one.
#[derive(Debug)]
struct Work {
    action: Action,
    /// The folder whose repository a bare number means, from the call's
    /// own; `None` when that cannot be told, or the command names another.
    dir: Option<PathBuf>,
    named: Option<PullRequest>,
    /// The number its arguments give without saying whose.
    number: Option<u64>,
    /// Its output went into another program, so what shows may be any part
    /// of it, such as a line of what a person wrote.
    piped: bool,
    prints: Prints,
    /// The repository `--repo` names.
    repo: Option<String>,
}

impl Work {
    /// Whether `pull` can be the one this command gives only by number, or
    /// not at all.
    fn may_be(&self, pull: &PullRequest) -> bool {
        self.number.is_none_or(|number| number == pull.number)
    }
}

/// The pull requests a call worked on, each once.
#[derive(Default)]
struct Found(Vec<PullRequest>);

impl Found {
    fn changed(&mut self, mut pull: PullRequest, actions: &[Action]) {
        if let Some(known) = self.0.iter_mut().find(|known| known.is(&pull)) {
            known.record(actions);
        } else if self.0.len() < MAX_FOUND {
            pull.record(actions);
            self.0.push(pull);
        }
    }

    /// A read says nothing of a pull request the call also changed.
    fn viewed(&mut self, pull: PullRequest) {
        if !self.0.iter().any(|known| known.is(&pull)) {
            self.changed(pull, &[Action::Viewed]);
        }
    }
}

/// The pull requests `tool` worked on, each once with what was done to it.
/// `command` is the whole command the call ran, when the session kept it
/// from the call's input; the title shows only its first line. `repo_in`
/// gives the `OWNER/REPO` that `gh` means in a folder, given from the one
/// the call ran in; it is asked only for a read nothing else names.
pub(crate) fn found(
    tool: &Tool,
    command: Option<&str>,
    repo_in: &mut dyn FnMut(&Path) -> Option<String>,
) -> Vec<PullRequest> {
    if tool.status != ToolStatus::Completed
        || !matches!(tool.kind, ToolKind::Execute | ToolKind::Other)
    {
        return Vec::new();
    }
    let text = command.map_or_else(
        || command_text(&tool.title),
        |command| head(command, MAX_COMMAND).to_owned(),
    );
    let work: Vec<Work> = commands(&words(without_here_documents(&text)))
        .into_iter()
        .filter(|command| !elsewhere(&command.words))
        .filter_map(|command| {
            gh_pr(&command)
                .or_else(|| gh_api(&command))
                .or_else(|| git_push(&command))
        })
        .collect();
    let printed: Vec<&str> = tool
        .content
        .iter()
        .filter_map(|content| match content {
            ToolContent::Text { text } => Some(head(text, MAX_OUTPUT)),
            _ => None,
        })
        .collect();
    let (reads, changes): (Vec<Work>, Vec<Work>) = work
        .into_iter()
        .partition(|command| command.action == Action::Viewed);
    // Changes first, so reading many pull requests never leaves out one the
    // call changed.
    let mut found = Found::default();
    for command in &changes {
        if let Some(pull) = &command.named {
            found.changed(pull.clone(), &[command.action]);
        }
    }
    // What the call printed names the pull requests of the commands that
    // named none, such as `gh pr create`; those commands' actions are
    // theirs. A pull request a command named keeps only its own.
    let named = |pull: &PullRequest| {
        changes
            .iter()
            .any(|command| command.named.as_ref().is_some_and(|known| known.is(pull)))
    };
    let unnamed: Vec<&Work> = changes
        .iter()
        .filter(|command| command.named.is_none())
        .collect();
    if reads.is_empty() {
        for pull in printed::any(&unnamed, &printed) {
            let actions: Vec<Action> = unnamed
                .iter()
                .filter(|command| command.may_be(&pull))
                .map(|command| command.action)
                .collect();
            if !actions.is_empty() && !named(&pull) {
                found.changed(pull, &actions);
            }
        }
        return found.0;
    }
    // A read prints text that may mention any pull request, so beside one
    // each change is given only what it prints itself.
    let loose = reads
        .iter()
        .any(|command| command.piped || command.prints == Prints::Text);
    for command in &unnamed {
        for pull in printed::own(command, &printed, loose, repo_in) {
            if !named(&pull) {
                found.changed(pull, &[command.action]);
            }
        }
    }
    for pull in printed::read(&reads, &printed, repo_in) {
        found.viewed(pull);
    }
    found.0
}

/// The command a call's title shows: agents such as Claude Code put it in
/// backticks, escaping those inside, and a command of several lines shows
/// its first, followed by how many more there are.
fn command_text(title: &str) -> String {
    let title = head(title.trim(), MAX_COMMAND);
    let inner = title
        .strip_prefix('`')
        .and_then(|rest| {
            rest.strip_suffix('`').or_else(|| {
                let (first, more) = rest.rsplit_once("` (+")?;
                more.ends_with(" more line)")
                    .then_some(first)
                    .or_else(|| more.ends_with(" more lines)").then_some(first))
            })
        })
        .unwrap_or(title);
    inner.replace("\\`", "`")
}

/// Whether `command` sets `GH_HOST` to a host other than github.com, so
/// what `gh` changes is not a pull request this can name.
fn elsewhere(command: &[&str]) -> bool {
    command.iter().any(|word| {
        word.strip_prefix("GH_HOST=")
            .is_some_and(|host| !is_github(host))
    })
}

fn is_github(host: &str) -> bool {
    host.eq_ignore_ascii_case("github.com")
}

/// `command` without the bodies of its here-documents (`<<EOF` … `EOF`),
/// which are a file's text, not commands. A body never closed runs to the
/// end, so what follows an unreadable one is left unread too.
fn without_here_documents(command: &str) -> String {
    let mut kept = String::with_capacity(command.len());
    let mut pending: Vec<(String, bool)> = Vec::new();
    let mut lines = command.split_inclusive('\n');
    while let Some(line) = lines.next() {
        kept.push_str(line);
        pending.extend(delimiters(line));
        for (delimiter, tabs) in pending.drain(..) {
            for body in lines.by_ref() {
                let body = body.trim_end_matches(['\n', '\r']);
                let body = if tabs {
                    body.trim_start_matches('\t')
                } else {
                    body
                };
                if body == delimiter {
                    break;
                }
            }
        }
    }
    kept
}

/// The here-documents `line` starts, in order: each delimiter, and whether
/// `<<-` lets its closing line be indented with tabs. A `<<` in quotes or a
/// comment is text, and `<<<` is a string, not a document.
fn delimiters(line: &str) -> Vec<(String, bool)> {
    let mut found = Vec::new();
    let mut quote = None;
    let mut chars = line.char_indices().peekable();
    while let Some((at, ch)) = chars.next() {
        match (quote, ch) {
            (Some(open), ch) if ch == open => quote = None,
            (Some('"'), '\\') => {
                chars.next();
            }
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(ch),
            (None, '\\') => {
                chars.next();
            }
            (None, '#') if line[..at].ends_with(char::is_whitespace) || at == 0 => break,
            (None, '<') if line[at..].starts_with("<<<") => {
                while chars.next_if(|&(_, ch)| ch == '<').is_some() {}
            }
            (None, '<') if line[at..].starts_with("<<") => {
                chars.next();
                let after = &line[at + 2..];
                let (tabs, after) = match after.strip_prefix('-') {
                    Some(after) => (true, after),
                    None => (false, after),
                };
                let word: String = after
                    .trim_start()
                    .chars()
                    .take_while(|ch| {
                        !ch.is_whitespace() && !matches!(ch, ';' | '&' | '|' | ')' | '<' | '>')
                    })
                    .filter(|ch| !matches!(ch, '\'' | '"' | '\\'))
                    .collect();
                if !word.is_empty() {
                    found.push((word, tabs));
                }
            }
            (None, _) => {}
        }
    }
    found
}

/// At most `limit` bytes of `text`, cut at a character.
fn head(text: &str, limit: usize) -> &str {
    if text.len() <= limit {
        return text;
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// A word of a command, or a separator between two commands.
#[derive(Debug, PartialEq, Eq)]
enum Word {
    Text(String),
    Break(Then),
    /// A parenthesis, where a subshell may begin or end.
    Group,
}

/// When the command after a separator runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Then {
    /// `;` or a newline.
    Always,
    /// `&&`.
    And,
    /// `&`, which puts what came before in a shell of its own.
    Background,
    /// `||`.
    Or,
    /// `|`, between two commands that may each be in a shell of its own.
    Pipe,
}

/// `command` in words, with quotes taken off and separators (`;`, `&`, `|`,
/// a newline, or a parenthesis) between commands.
fn words(command: String) -> Vec<Word> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut started = false;
    let mut chars = command.chars().peekable();
    let end_word = |words: &mut Vec<Word>, word: &mut String, started: &mut bool| {
        if *started {
            words.push(Word::Text(std::mem::take(word)));
            *started = false;
        }
    };
    while let Some(ch) = chars.next() {
        match ch {
            '\'' => {
                started = true;
                word.extend(chars.by_ref().take_while(|&ch| ch != '\''));
            }
            '"' => {
                started = true;
                while let Some(ch) = chars.next() {
                    match ch {
                        '"' => break,
                        '\\' => word.extend(chars.next()),
                        ch => word.push(ch),
                    }
                }
            }
            '\\' => {
                started = true;
                word.extend(chars.next().filter(|&ch| ch != '\n'));
            }
            '(' | ')' => {
                end_word(&mut words, &mut word, &mut started);
                words.push(Word::Group);
            }
            // A redirection, as in `2>&1` or `&>file`.
            '&' if word.ends_with(['>', '<']) || chars.peek() == Some(&'>') => {
                started = true;
                word.push(ch);
            }
            ';' | '&' | '|' | '\n' => {
                end_word(&mut words, &mut word, &mut started);
                let then = match ch {
                    '&' if chars.next_if_eq(&'&').is_some() => Then::And,
                    '&' => Then::Background,
                    '|' if chars.next_if_eq(&'|').is_some() => Then::Or,
                    '|' => {
                        chars.next_if_eq(&'&');
                        Then::Pipe
                    }
                    _ => Then::Always,
                };
                if words
                    .last()
                    .is_some_and(|last| !matches!(last, Word::Break(_)))
                {
                    words.push(Word::Break(then));
                }
            }
            ch if ch.is_whitespace() => end_word(&mut words, &mut word, &mut started),
            ch => {
                started = true;
                word.push(ch);
            }
        }
    }
    end_word(&mut words, &mut word, &mut started);
    words
}

/// One command of a call.
struct Run<'a> {
    /// The folder it ran in, from the call's own, when that can be told.
    dir: Option<PathBuf>,
    piped: bool,
    words: Vec<&'a str>,
}

/// Each command's words, between separators, and where it ran.
fn commands(words: &[Word]) -> Vec<Run<'_>> {
    // A variable that points `gh` or `git` elsewhere may outlive its command.
    let pointed = words.iter().any(|word| {
        matches!(word, Word::Text(text)
            if ["GH_REPO=", "GH_HOST=", "GIT_DIR="].iter().any(|name| text.starts_with(name)))
    });
    let mut folder = Folder {
        dir: (!pointed).then(PathBuf::new),
        ..Folder::default()
    };
    let mut runs = Vec::new();
    let mut current = Vec::new();
    let mut before = None;
    for word in words.iter().chain([&Word::Break(Then::Always)]) {
        let then = match word {
            Word::Text(text) => {
                current.push(text.as_str());
                continue;
            }
            Word::Break(then) => Some(*then),
            Word::Group => None,
        };
        let command = std::mem::take(&mut current);
        let dir = folder.dir.clone();
        folder.step(&command, before, then);
        runs.push(Run {
            dir,
            piped: then == Some(Then::Pipe),
            words: command,
        });
        before = then;
    }
    runs
}

/// Where the commands of a call run, followed only as far as each `cd`
/// surely ran, and in the shell the next command runs in.
#[derive(Default)]
struct Folder {
    /// The folder once this list of commands ends, when a `cd` of it left
    /// one; `None` when that cannot be told.
    after: Option<PathBuf>,
    /// An `if`, a loop, or a function began, so a `cd` may not run.
    compound: bool,
    /// The next command runs only as the ones before it in the list ended.
    conditional: bool,
    /// The folder the next command runs in.
    dir: Option<PathBuf>,
    /// A `cd` ran anywhere before.
    moved: bool,
    /// A `cd` ran in this list, the commands joined by `&&`, `||`, or `|`.
    moved_in_list: bool,
}

impl Folder {
    /// Steps past `command`, between the separators `before` and `then`;
    /// a parenthesis is none.
    fn step(&mut self, command: &[&str], before: Option<Then>, then: Option<Then>) {
        self.compound |= command.first().is_some_and(|word| {
            matches!(
                *word,
                "case" | "for" | "function" | "if" | "select" | "until" | "while" | "{"
            )
        });
        if changes_folder(command) {
            let own_shell = before == Some(Then::Pipe) || then == Some(Then::Pipe);
            self.dir = self
                .dir
                .take()
                .filter(|_| !own_shell && !self.compound)
                .and_then(|dir| Some(dir.join(cd_target(command)?)));
            self.after = self.dir.clone().filter(|_| !self.conditional);
            self.moved = true;
            self.moved_in_list = true;
        }
        match then {
            Some(Then::And) => self.conditional = true,
            Some(Then::Or) => {
                self.conditional = true;
                // What follows runs when the `cd` failed, or not.
                if self.moved_in_list {
                    self.dir = None;
                }
            }
            Some(Then::Pipe) => {}
            Some(Then::Always) => {
                if self.moved_in_list {
                    self.dir = self.after.take();
                }
                self.end_list();
            }
            Some(Then::Background) => {
                if self.moved_in_list {
                    self.dir = None;
                }
                self.end_list();
            }
            // Whether the `cd` was inside the subshell is not followed.
            None => {
                if self.moved {
                    self.dir = None;
                    self.after = None;
                }
            }
        }
    }

    fn end_list(&mut self) {
        self.conditional = false;
        self.moved_in_list = false;
    }
}

fn changes_folder(command: &[&str]) -> bool {
    command
        .iter()
        .any(|word| matches!(*word, "cd" | "chdir" | "pushd" | "popd"))
}

/// The folder a plain `cd FOLDER` names; `None` for anything a shell would
/// expand or that may not have run.
fn cd_target<'a>(command: &[&'a str]) -> Option<&'a str> {
    let (program, args) = command.split_first()?;
    let mut args = args
        .iter()
        .filter(|arg| !arg.contains('>') && !matches!(**arg, "--" | "-P" | "-L"));
    let target = *args.next()?;
    (*program == "cd"
        && args.next().is_none()
        && !target.is_empty()
        && !target.starts_with(['-', '~'])
        && !target.contains(['$', '`', '*', '?', '[', '{']))
    .then_some(target)
}

/// Whether `gh` runs here, rather than on another machine, in a container,
/// or only in another program's arguments.
fn runs_here(command: &[&str]) -> bool {
    command
        .iter()
        .take_while(|word| !runs(word, "gh"))
        .all(|word| {
            matches!(
                *word,
                "!" | "-c"
                    | "-lc"
                    | "command"
                    | "do"
                    | "else"
                    | "env"
                    | "if"
                    | "then"
                    | "time"
                    | "until"
                    | "while"
                    | "{"
            ) || ["bash", "sh", "zsh"].iter().any(|shell| runs(word, shell))
                || (!word.starts_with('-') && word.contains('='))
        })
}

/// Whether `word` runs `program`, by any path.
fn runs(word: &str, program: &str) -> bool {
    let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
    name.strip_suffix(".exe").unwrap_or(name) == program
}

/// The words after `gh SUBCOMMAND`, wherever it starts in `command`.
fn gh<'a>(command: &'a [&'a str], subcommand: &str) -> Option<&'a [&'a str]> {
    let at = command
        .windows(2)
        .position(|pair| runs(pair[0], "gh") && pair[1] == subcommand)?;
    Some(&command[at + 2..])
}

/// `gh pr` options that take a value as the next word, for every verb
/// read; `merge` and `review` have their own, where `-r`, `-m`, and `-c`
/// are switches.
const PR_VALUES: &[&str] = &[
    "--add-assignee",
    "--add-label",
    "--add-project",
    "--add-reviewer",
    "--assignee",
    "--base",
    "--body",
    "--body-file",
    "--comment",
    "--head",
    "--label",
    "--milestone",
    "--project",
    "--recover",
    "--remove-assignee",
    "--remove-label",
    "--remove-project",
    "--remove-reviewer",
    "--repo",
    "--reviewer",
    "--template",
    "--title",
    "-B",
    "-F",
    "-H",
    "-R",
    "-T",
    "-a",
    "-b",
    "-c",
    "-l",
    "-m",
    "-p",
    "-r",
    "-t",
];
/// Those of the commands that only read, where `-c` and `-f` are switches.
const READ_VALUES: &[&str] = &[
    "--branch",
    "--color",
    "--exclude",
    "--interval",
    "--jq",
    "--json",
    "--repo",
    "--template",
    "--worktree",
    "-R",
    "-b",
    "-e",
    "-i",
    "-q",
    "-t",
];
const REVIEW_VALUES: &[&str] = &["--body", "--body-file", "--repo", "-F", "-R", "-b"];
const MERGE_VALUES: &[&str] = &[
    "--author-email",
    "--body",
    "--body-file",
    "--match-head-commit",
    "--repo",
    "--subject",
    "-A",
    "-F",
    "-R",
    "-b",
    "-t",
];

/// A `gh pr` command that changes one pull request, or reads one.
fn gh_pr(command: &Run<'_>) -> Option<Work> {
    let (verb, args) = gh(&command.words, "pr")?.split_first()?;
    let flag = |name: &str| args.contains(&name);
    let action = match *verb {
        "create" | "new" => Action::Created,
        "edit" => Action::Edited,
        "merge" if flag("--auto") || flag("--disable-auto") => Action::Edited,
        "merge" => Action::Merged,
        "comment" => Action::Commented,
        "review" => Action::Reviewed,
        "ready" if flag("--undo") => Action::Edited,
        "ready" => Action::Ready,
        "close" => Action::Closed,
        "reopen" => Action::Reopened,
        "view" | "diff" | "checks" | "checkout" | "co" => Action::Viewed,
        _ => return None,
    };
    let values = match *verb {
        "merge" => MERGE_VALUES,
        "review" => REVIEW_VALUES,
        _ if action == Action::Viewed => READ_VALUES,
        _ => PR_VALUES,
    };
    let (mut repo, mut json, mut jq, mut template) = (None, None, None, false);
    let mut target = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let (name, inline) = match arg.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(value)),
            _ => (*arg, None),
        };
        if let Some(value) = arg.strip_prefix("-R").filter(|value| !value.is_empty()) {
            repo = Some(value.strip_prefix('=').unwrap_or(value));
        } else if values.contains(&name) {
            let value = inline.or_else(|| args.next().copied());
            match name {
                "-R" | "--repo" => repo = Some(value.unwrap_or_default()),
                "--json" => json = value,
                "-q" | "--jq" => jq = value,
                "-t" | "--template" => template = true,
                _ => {}
            }
        } else if target.is_none() && !arg.starts_with('-') {
            target = Some(*arg);
        }
    }
    // The pull request a command names: its address, or its number with
    // `--repo`. Without either, its own messages name it. `create` takes
    // none: what it makes is in what it prints.
    let target = target.filter(|_| action != Action::Created);
    let number = target.and_then(|arg| arg.strip_prefix('#').unwrap_or(arg).parse().ok());
    let named = target.and_then(|arg| {
        PullRequest::parse(arg).or_else(|| PullRequest::new(repo?, number?, Vec::new()))
    });
    let prints = match (*verb, json, jq) {
        (_, _, _) if action != Action::Viewed => Prints::Message,
        ("view", None, None) if !template && !flag("--comments") && !flag("-c") => Prints::Header,
        ("view", Some(fields), None) if !template => Prints::Json(
            fields
                .split(',')
                .map(|field| field.trim().to_owned())
                .collect(),
        ),
        ("view", Some(_), Some(".url")) => Prints::Address,
        ("view", _, _) => Prints::Text,
        _ => Prints::Nothing,
    };
    Some(Work {
        action,
        dir: command
            .dir
            .clone()
            .filter(|_| repo.is_none() && runs_here(&command.words)),
        named,
        number,
        piped: command.piped,
        prints,
        repo: repo
            .filter(|repo| PullRequest::new(repo, 1, Vec::new()).is_some())
            .map(str::to_owned),
    })
}

/// `gh api` options that take a value as the next word.
const API_VALUES: &[&str] = &[
    "--cache",
    "--field",
    "--header",
    "--hostname",
    "--input",
    "--jq",
    "--method",
    "--preview",
    "--raw-field",
    "--template",
    "-F",
    "-H",
    "-X",
    "-f",
    "-p",
    "-q",
    "-t",
];

/// A `gh api` request for a pull request:
/// `repos/OWNER/REPO/pulls/NUMBER[/PART]`. It writes with a method other
/// than `GET`, or with fields, which `gh` sends as a `POST`; else it reads.
fn gh_api(command: &Run<'_>) -> Option<Work> {
    let args = gh(&command.words, "api")?;
    let mut path = None;
    let mut method = None;
    let mut prints = Prints::Nothing;
    let mut fields = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let (name, inline) = match arg.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(value)),
            _ => (*arg, None),
        };
        if !API_VALUES.contains(&name) {
            if !arg.starts_with('-') && path.is_none() {
                path = Some(*arg);
            }
            continue;
        }
        let value = inline.or_else(|| args.next().copied());
        match name {
            "--hostname" if !value.is_some_and(is_github) => return None,
            "-X" | "--method" => method = value,
            "-q" | "--jq" | "-t" | "--template" => prints = Prints::Text,
            "-f" | "-F" | "--field" | "--raw-field" => fields.extend(value),
            "--input" => fields.push(""),
            _ => {}
        }
    }
    let writes = method.map_or(!fields.is_empty(), |method| {
        !method.eq_ignore_ascii_case("GET")
    });
    let path = path?;
    let path = path.split_once('?').map_or(path, |(path, _)| path);
    let mut parts = path.trim_start_matches('/').split('/');
    let (repos, owner, repo, pulls, number) = (
        parts.next()?,
        parts.next()?,
        parts.next()?,
        parts.next()?,
        parts.next()?,
    );
    if repos != "repos" || pulls != "pulls" {
        return None;
    }
    let number = number.parse().ok()?;
    let named = PullRequest::new(&format!("{owner}/{repo}"), number, Vec::new());
    if !writes {
        // `gh` fills these in from the folder it runs in.
        let here = owner == "{owner}" && repo == "{repo}" && runs_here(&command.words);
        return (named.is_some() || here).then(|| Work {
            action: Action::Viewed,
            dir: command.dir.clone().filter(|_| here),
            named,
            number: Some(number),
            piped: command.piped,
            prints,
            repo: None,
        });
    }
    let named = Some(named?);
    let state = |value: &str| fields.contains(&format!("state={value}").as_str());
    let action = match parts.next() {
        Some("merge") => Action::Merged,
        Some("comments") => Action::Commented,
        Some("reviews") => Action::Reviewed,
        Some(_) => Action::Edited,
        None if state("closed") => Action::Closed,
        None if state("open") => Action::Reopened,
        None => Action::Edited,
    };
    Some(Work {
        action,
        dir: None,
        named,
        number: None,
        piped: command.piped,
        prints: Prints::Nothing,
        repo: None,
    })
}

/// `git push`, past `git`'s own options; what it printed may name the pull
/// request the branch belongs to.
fn git_push(command: &Run<'_>) -> Option<Work> {
    let at = command.words.iter().position(|word| runs(word, "git"))?;
    let mut args = command.words[at + 1..].iter();
    while let Some(arg) = args.next() {
        match *arg {
            "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" => {
                args.next();
            }
            arg if arg.starts_with('-') => {}
            "push" => {
                return Some(Work {
                    action: Action::Pushed,
                    dir: None,
                    named: None,
                    number: None,
                    piped: command.piped,
                    prints: Prints::Remote,
                    repo: None,
                });
            }
            _ => return None,
        }
    }
    None
}

/// Every pull request address in `text`.
fn addresses(text: &str) -> impl Iterator<Item = PullRequest> + '_ {
    text.match_indices(HOST)
        .filter_map(|(at, _)| PullRequest::scan(&text[at..]).map(|(pull, _)| pull))
}

/// The pull requests `gh pr` names in its messages, such as
/// `✓ Merged pull request OWNER/REPO#7 (Title)`.
fn messages(text: &str) -> impl Iterator<Item = PullRequest> + '_ {
    const PHRASE: &str = "pull request ";
    // ASCII lowering keeps every byte where it was.
    let lowered = text.to_ascii_lowercase();
    let starts: Vec<usize> = lowered
        .match_indices(PHRASE)
        .map(|(at, _)| at + PHRASE.len())
        .collect();
    starts.into_iter().filter_map(move |start| {
        let rest = &text[start..];
        let reference = rest.split(char::is_whitespace).next()?;
        let reference = reference.trim_end_matches(|ch: char| !ch.is_ascii_digit());
        let (repo, number) = reference.split_once('#')?;
        PullRequest::new(repo, number.parse().ok()?, Vec::new())
    })
}

/// A direct commit in this tool's original folder, including shell argument
/// lists joined by the ACP adapter. Never infer it from an argument to echo.
pub(crate) fn commits_here(command: &str) -> bool {
    let text = command_text(command);
    if !text.contains("commit") {
        return false;
    }
    commands(&words(without_here_documents(&text)))
        .iter()
        .any(|run| {
            if run.dir.as_deref() != Some(Path::new("")) {
                return false;
            }
            let words = match run.words.as_slice() {
                [shell, "-lc" | "-c", rest @ ..]
                    if ["sh", "bash", "zsh"].iter().any(|name| runs(shell, name)) =>
                {
                    rest
                }
                words => words,
            };
            matches!(words, [git, "commit", ..] if runs(git, "git"))
        })
}

#[cfg(test)]
mod tests;
