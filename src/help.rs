//! Every command of the terminal: its names, its category and how to use it.

use crate::text;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Files,
    Text,
    System,
    Network,
    Apps,
    Projects,
}

pub const GROUPS: &[(Group, &str)] = &[
    (Group::Files, "Files and folders"),
    (Group::Text, "Text"),
    (Group::System, "System"),
    (Group::Network, "Network"),
    (Group::Apps, "Apps"),
    (Group::Projects, "Projects"),
];

pub struct Command {
    /// The first one is the main name, the others are aliases.
    pub names: &'static [&'static str],
    pub group: Group,
    pub summary: &'static str,
    /// What follows the name.
    pub usage: &'static str,
    pub details: &'static [&'static str],
    pub examples: &'static [&'static str],
}

const fn command(
    names: &'static [&'static str],
    group: Group,
    summary: &'static str,
    usage: &'static str,
    details: &'static [&'static str],
    examples: &'static [&'static str],
) -> Command {
    Command {
        names,
        group,
        summary,
        usage,
        details,
        examples,
    }
}

const LINES: &str = "Without a file it reads what a pipe sends, as in: dir | sort";

#[rustfmt::skip]
pub const COMMANDS: &[Command] = &[
    command(&["dir", "ls"], Group::Files, "List a folder", "[folder or pattern]", &[], &["dir", "dir docs", "dir *.txt"]),
    command(&["cd"], Group::Files, "Change folder, or show the current one", "[folder]", &[], &["cd docs", "cd ..", "cd \\"]),
    command(&["mkdir", "md"], Group::Files, "Create folders", "<folder>...", &["Missing folders on the way are created too."], &["mkdir docs", "mkdir a\\b\\c"]),
    command(&["rmdir", "rd"], Group::Files, "Delete a folder", "[/s] <folder>...", &["/s  Include everything inside. There is no recycle bin."], &["rmdir empty", "rmdir /s old"]),
    command(&["copy", "cp"], Group::Files, "Copy files or a folder", "<from> <to>", &["Nothing is overwritten. A pattern copies files into an existing folder."], &["copy a.txt b.txt", "copy *.md docs"]),
    command(&["move", "mv"], Group::Files, "Move files or a folder", "<from> <to>", &["Nothing is overwritten. A pattern moves files into an existing folder."], &["move a.txt docs", "move *.log logs"]),
    command(&["ren", "rename"], Group::Files, "Rename a file or folder", "<old> <new>", &[], &["ren draft.txt final.txt"]),
    command(&["del", "erase", "rm"], Group::Files, "Delete files", "<file or pattern>...", &["There is no recycle bin. Folders are deleted with rmdir."], &["del a.txt", "del *.tmp"]),
    command(&["touch"], Group::Files, "Create an empty file, or update its date", "<file>...", &[], &["touch notes.txt"]),
    command(&["tree"], Group::Files, "Show folders as a tree", "[folder]", &[], &["tree", "tree docs"]),
    command(&["where"], Group::Files, "Find files by name, here and in the folders below", "<name or pattern>", &[], &["where *.json", "where readme.md"]),
    command(&["attrib"], Group::Files, "Show the attributes of files", "[file or pattern]", &["A archive, S system, H hidden, R read-only, L link. They can only be viewed."], &["attrib", "attrib *.txt"]),
    command(&["hash"], Group::Files, "Show the SHA-256 of files", "<file or pattern>...", &[], &["hash app.zip"]),
    command(&["zip"], Group::Files, "Pack files and folders", "<archive.zip> <file, folder or pattern>...", &["Links and .git folders are left out."], &["zip docs.zip docs", "zip all.zip *.txt photos"]),
    command(&["unzip"], Group::Files, "Unpack a zip file into a new folder", "<archive.zip> [new folder]", &["Archives with links, unsafe names or too much content are refused."], &["unzip docs.zip", "unzip docs.zip copy"]),

    command(&["type", "cat"], Group::Text, "Show text files", "<file or pattern>...", &[], &["type readme.md"]),
    command(&["echo"], Group::Text, "Print text, or write it to a file", "[text] [> file or >> file]", &["> replaces the file and >> adds to it. Both work after most commands."], &["echo hello", "echo hello > a.txt", "dir >> list.txt"]),
    command(&["more"], Group::Text, "Show text one page at a time", "[file]", &[LINES, "Space shows the next page, Enter the next line, and Q ends it."], &["more readme.md", "tree | more"]),
    command(&["head"], Group::Text, "Show the first lines", "[-n count] [file]...", &["It shows 10 lines unless you ask for others.", LINES], &["head readme.md", "dir | head -n 3"]),
    command(&["tail"], Group::Text, "Show the last lines", "[-n count] [file]...", &["It shows 10 lines unless you ask for others.", LINES], &["tail log.txt", "tail -n 50 log.txt"]),
    command(&["find"], Group::Text, "Show the lines that contain a text", "[/i] [/n] [/v] [/c] \"text\" [file]...", &["/i  Ignore upper and lower case", "/n  Show line numbers", "/v  Show the other lines", "/c  Only count", LINES], &["find \"error\" log.txt", "dir | find /i \"readme\""]),
    command(&["findstr", "grep"], Group::Text, "Show the lines that fit a regular expression", "[-i] [-n] [-v] [-c] [-r] <expression> [file or folder]...", &["-i  Ignore upper and lower case", "-n  Show line numbers", "-v  Show the other lines", "-c  Only count", "-r  Search a folder and everything below it", LINES], &["grep -n \"^import\" app.js", "grep -r -i todo src", "findstr /i error log.txt"]),
    command(&["sort"], Group::Text, "Sort lines", "[/r] [/n] [/u] [file]", &["/r  Reverse", "/n  By the number at the start", "/u  Without repeated lines", LINES], &["sort names.txt", "type names.txt | sort /r"]),
    command(&["wc"], Group::Text, "Count lines, words and bytes", "[-l] [-w] [-c] [file]...", &["-l  Lines", "-w  Words", "-c  Bytes", LINES], &["wc readme.md", "dir | wc -l"]),
    command(&["fc", "diff"], Group::Text, "Compare two files", "<file> <file>", &["- marks lines of the first file and + those of the second."], &["fc old.txt new.txt"]),

    command(&["help"], Group::System, "Show the commands, or explain one", "[command]", &[], &["help", "help grep", "grep /?"]),
    command(&["cls", "clear"], Group::System, "Clear the screen", "", &[], &["cls"]),
    command(&["ver"], Group::System, "Show the version of PoofPC", "", &[], &["ver"]),
    command(&["hostname"], Group::System, "Show the name of this pretend PC", "", &[], &["hostname"]),
    command(&["whoami"], Group::System, "Show your user name in PoofPC", "", &["You can change it in Settings."], &["whoami"]),
    command(&["systeminfo"], Group::System, "Describe this pretend PC", "", &["The hardware is simulated. Your real PC is never shown."], &["systeminfo"]),
    command(&["date"], Group::System, "Show the date", "", &["It can only be viewed."], &["date"]),
    command(&["time"], Group::System, "Show the time", "", &["It can only be viewed."], &["time"]),
    command(&["uptime"], Group::System, "Show how long this session has been open", "", &[], &["uptime"]),
    command(&["set"], Group::System, "Show or change variables of this terminal", "[name[=value]]", &["Use one with %name%. Variables of your real PC are never shown, and scripts do not get these."], &["set", "set DIR=docs", "cd %DIR%", "set DIR="]),
    command(&["history"], Group::System, "Show what you typed in this terminal", "[/c]", &["/c  Forget it"], &["history", "history | find \"git\""]),
    command(&["title"], Group::System, "Change the title of this window", "[text]", &["Without a text it goes back to normal."], &["title Server"]),
    command(&["color"], Group::System, "Change the colors of this terminal", "[background and text]", &["Two digits from 0 to F: 0 black, 1 blue, 2 green, 3 teal, 4 red, 5 purple, 6 gold, 7 light gray,", "8 gray, 9 light blue, A light green, B light teal, C light red, D pink, E yellow, F white.", "Without them it goes back to normal."], &["color 0a", "color 1f", "color"]),
    command(&["tasklist"], Group::System, "Show what is running in PoofPC", "", &["Programs of your real PC are never listed."], &["tasklist", "tasklist | find \"pnpm\""]),
    command(&["taskkill"], Group::System, "End something that is running in PoofPC", "[/f] /pid <number> or /im <name>", &["/f  Do not ask about unsaved work", "It cannot end programs of your real PC."], &["taskkill /pid 1004", "taskkill /im notepad"]),
    command(&["shutdown"], Group::System, "Shut down PoofPC, or restart it with /r", "[/s] or [/r]", &["Everything in the session is erased."], &["shutdown", "shutdown /r"]),
    command(&["restart"], Group::System, "Erase everything and start again", "", &["It asks first. Your settings are kept."], &["restart"]),
    command(&["exit"], Group::System, "Close this terminal", "", &[], &["exit"]),

    command(&["ipconfig"], Group::Network, "Show the simulated network address", "", &["Your real network is never shown or changed."], &["ipconfig"]),
    command(&["ping"], Group::Network, "Check whether a public address answers", "[-n count] <name or address>", &["Private addresses are refused. Many networks and servers ignore pings."], &["ping example.com", "ping -n 2 1.1.1.1"]),
    command(&["nslookup"], Group::Network, "Look up the addresses of a public name", "<name>", &[], &["nslookup example.com"]),
    command(&["curl"], Group::Network, "Download a page or file with GET", "[-L] [-o file] <address>", &["-L  Follow redirects", "-o  Save it in the session, up to 200 MB. Without it, up to 1 MB of text is shown."], &["curl https://example.com", "curl -L -o page.html https://example.com"]),
    command(&["netstat"], Group::Network, "Show the servers that run in PoofPC", "", &["Connections of your real PC are never listed."], &["netstat"]),

    command(&["notepad"], Group::Apps, "Write or edit a text file", "[file]", &[], &["notepad", "notepad todo.txt"]),
    command(&["start"], Group::Apps, "Open a file, folder or web address", "<file, folder or address>", &["Files open in Notepad and pages in the PoofPC browser. Nothing is ever run."], &["start docs", "start readme.md", "start https://example.com"]),

    command(&["git"], Group::Projects, "Use a public repository", "clone | status | log | diff | branch | checkout | pull", &["Runs the Git of your PC. Only public https addresses work."], &["git clone https://github.com/owner/project", "git log"]),
    command(&["pnpm"], Group::Projects, "Install and run a web project", "install | start | dev | build | test | run <script>", &["Runs the Node and pnpm of your PC. Ctrl+C stops it."], &["pnpm install", "pnpm dev", "pnpm run lint"]),
];

pub fn find(name: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|c| c.names.contains(&name))
}

/// The command that was probably meant.
pub fn closest(typed: &str) -> Option<&'static str> {
    let names = COMMANDS.iter().flat_map(|c| c.names);
    let score = |name: &&&'static str| {
        let mut letters = [typed, name].map(|t| t.chars().collect::<Vec<_>>());
        letters.iter_mut().for_each(|l| l.sort_unstable());
        // Two swapped letters are one mistake, as in `dri`.
        let swapped = letters[0] == letters[1];
        text::distance(typed, name) - usize::from(swapped && typed != **name)
    };
    let best = names.min_by_key(score)?;
    // Short names are similar to almost anything.
    let limit = if best.len() <= 3 { 1 } else { 2 };
    (score(&best) <= limit).then_some(*best)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_mistakes_lead_to_the_closest_command() {
        for (typed, want) in [
            ("dri", Some("dir")),
            ("mkidr", Some("mkdir")),
            ("ipcofnig", Some("ipconfig")),
            ("gti", Some("git")),
            ("taskist", Some("tasklist")),
            ("format", None),
            ("x", None),
            ("ñandú", None),
        ] {
            assert_eq!(closest(typed), want, "{typed}");
        }
    }

    #[test]
    fn every_name_is_unique_and_every_example_uses_its_command() {
        let mut names: Vec<_> = COMMANDS.iter().flat_map(|c| c.names).collect();
        let count = names.len();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), count);
        for command in COMMANDS {
            let used = |e: &&str| command.names.iter().any(|n| e.contains(n));
            assert!(command.examples.iter().any(used), "{}", command.names[0]);
        }
    }

    #[test]
    fn the_readme_lists_every_command() {
        let readme = include_str!("../README.md");
        for command in COMMANDS {
            let name = command.names[0];
            assert!(
                readme.contains(&format!("`{name}`")),
                "{name} is missing in README.md"
            );
        }
    }
}
