use error_stack::{Report, ResultExt};
use crate::command_utils::{capture_task_list, run_command, strip_ansi_codes, CommandOutput};
use crate::errors::KeeperError;
use crate::models::Task;
use crate::task;
use serde::de::{EnumAccess, IgnoredAny, VariantAccess, Visitor};
use serde::{Deserialize, Deserializer};
use std::collections::HashSet;
use std::fmt::Formatter;
use std::path::{Path, PathBuf};
use which::which;

#[derive(Deserialize, Debug, Default)]
struct Project {
    #[serde(rename = "@name")]
    pub name: Option<String>,
    #[serde(rename = "#content", default)]
    pub elements: Vec<Element>,
}

/// Elements at the top level
#[derive(Debug)]
enum Element {
    Target(Target),
    Import(Import),
    Include(Import),
    Other,
}

/// `#[serde(other)]` can't be used for other elements: it fails if they have nested ones, such as `<path>`.
impl<'de> Deserialize<'de> for Element {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ElementVisitor;

        impl<'de> Visitor<'de> for ElementVisitor {
            type Value = Element;

            fn expecting(&self, formatter: &mut Formatter) -> std::fmt::Result {
                formatter.write_str("an element")
            }

            fn visit_enum<A: EnumAccess<'de>>(self, data: A) -> Result<Element, A::Error> {
                let (name, content) = data.variant::<String>()?;
                match name.as_str() {
                    "target" | "extension-point" => content.newtype_variant().map(Element::Target),
                    "import" => content.newtype_variant().map(Element::Import),
                    "include" => content.newtype_variant().map(Element::Include),
                    _ => content.newtype_variant::<IgnoredAny>().map(|_| Element::Other),
                }
            }
        }

        deserializer.deserialize_enum("Element", &[], ElementVisitor)
    }
}

#[derive(Deserialize, Debug, Default)]
struct Target {
    /// It's required by Ant, but the parser ignores all elements after an invalid one without any error.
    #[serde(rename = "@name")]
    pub name: Option<String>,
    #[serde(rename = "@description")]
    pub description: Option<String>,
}

/// `<import>` or `<include>`: https://ant.apache.org/manual/Tasks/import.html
#[derive(Deserialize, Debug)]
struct Import {
    #[serde(rename = "@file")]
    file: Option<String>,
    #[serde(rename = "@as")]
    prefix: Option<String>,
    #[serde(rename = "@prefixSeparator")]
    separator: Option<String>,
    #[serde(rename = "@optional")]
    optional: Option<String>,
    /// other files, such as `<fileset>` and `<url>`
    #[serde(rename = "#content", default)]
    resources: Vec<IgnoredAny>,
}

impl Import {
    /// `false` if it depends on something that is known by Ant only, such as properties
    fn is_static(&self) -> bool {
        let is_literal = |value: &Option<String>| value.as_ref().is_none_or(|text| !text.is_empty() && !text.contains('$'));
        self.file.is_some()
            && self.resources.is_empty()
            && [&self.file, &self.prefix, &self.separator].into_iter().all(is_literal)
    }
}

/// How targets of an imported file are named
struct Naming {
    /// `as` of this file, or the file that imports it. The project name is used if it's `None`.
    prefix: Option<String>,
    separator: String,
    /// targets of `<include>` have the prefix always, and those of `<import>` can be executed without it too
    is_include: bool,
}

/// Targets of a build file, and the files imported by it
#[derive(Default)]
struct Targets {
    tasks: Vec<Task>,
    names: HashSet<String>,
    loaded_files: Vec<PathBuf>,
    /// files that lead to the current one
    loading_files: Vec<PathBuf>,
    /// some targets are known by Ant only, or it fails with the reason
    is_incomplete: bool,
}

impl Targets {
    /// As in Ant, targets of the file take precedence over those of imported files, no matter where they are.
    ///
    /// `path` is that given by the user, because imported files are relative to the link if it's a symbolic link, and
    /// `file` is the canonical one.
    fn load(&mut self, path: &Path, file: PathBuf, project: Project, naming: Option<&Naming>) {
        let project_name = project.name.filter(|name| !name.is_empty());
        for element in &project.elements {
            if let Element::Target(target) = element {
                self.add_target(target, project_name.as_deref(), naming);
            }
        }
        self.loaded_files.push(file.clone());
        self.loading_files.push(file.clone());
        for element in &project.elements {
            let (import, is_include) = match element {
                Element::Import(import) => (import, false),
                Element::Include(import) => (import, true),
                _ => continue,
            };
            if self.load_import(import, is_include, path, naming).is_none() {
                self.is_incomplete = true;
            }
        }
        self.loading_files.pop();
    }

    fn add_target(&mut self, target: &Target, project_name: Option<&str>, naming: Option<&Naming>) {
        let Some(name) = &target.name else {
            self.is_incomplete = true;
            return;
        };
        let Some(naming) = naming else {
            self.add(name.clone(), target, false);
            return;
        };
        let is_added = !naming.is_include && self.add(name.clone(), target, false);
        if let Some(prefix) = naming.prefix.as_deref().or(project_name) {
            // `common.build` is listed only if `build` is another target, which overrides it
            let hidden = is_added || is_internal(name);
            self.add(format!("{}{}{}", prefix, naming.separator, name), target, hidden);
        }
    }

    /// The first target is used for each name.
    fn add(&mut self, name: String, target: &Target, hidden: bool) -> bool {
        let is_new = self.names.insert(name.clone());
        if is_new && !is_internal(&name) {
            let mut task = task!(name, "ant", target.description.as_deref().unwrap_or_default());
            task.hidden = hidden;
            self.tasks.push(task);
        }
        is_new
    }

    /// `None` if only Ant knows its targets, or the reason of the failure
    fn load_import(&mut self, import: &Import, is_include: bool, from: &Path, naming: Option<&Naming>) -> Option<()> {
        if !import.is_static() {
            return None;
        }
        // Ant accepts both separators on all platforms
        let path = from.parent()?.join(import.file.as_ref()?.replace('\\', "/"));
        if !path.exists() && import.optional.as_deref() == Some("true") {
            return Some(());
        }
        let file = path.canonicalize().ok()?;
        if !is_include && self.loaded_files.contains(&file) {
            return Some(());
        }
        // included by itself
        if self.loading_files.contains(&file) {
            return None;
        }
        let data = std::fs::read_to_string(&file).ok()?;
        let project = parse_project(&data).ok()?;
        self.is_incomplete |= has_entities(&data);
        let outer_prefix = naming.and_then(|naming| naming.prefix.clone());
        let prefix = if is_include {
            let own_prefix = import.prefix.clone().or(project.name.clone()).filter(|prefix| !prefix.is_empty())?;
            match (outer_prefix, naming) {
                (Some(outer_prefix), Some(naming)) => Some(outer_prefix + &naming.separator + &own_prefix),
                _ => Some(own_prefix),
            }
        } else {
            import.prefix.clone().or(outer_prefix)
        };
        let separator = import.separator.clone().unwrap_or(".".to_owned());
        self.load(&path, file, project, Some(&Naming { prefix, separator, is_include }));
        Some(())
    }
}

/// `<!ENTITY common SYSTEM "common.xml">` imports a file by `&common;`, which is ignored by the parser.
fn has_entities(xml: &str) -> bool {
    xml.contains("<!ENTITY")
}

/// Ant can't execute targets such as `-init`, which are taken as options, so they are used only by other targets.
fn is_internal(name: &str) -> bool {
    name.starts_with('-')
}

pub fn is_available() -> bool {
    std::env::current_dir()
        .map(|dir| dir.join("build.xml").exists())
        .unwrap_or(false)
}

pub fn is_command_available() -> bool {
    which("ant").is_ok()
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    let path = std::env::current_dir().map(|dir| dir.join("build.xml")).change_context(KeeperError::InvalidBuildXml)?;
    let targets = load_targets(&path)?;
    let mut tasks = targets.tasks;
    if targets.is_incomplete {
        // It's not used for all projects, because it's slow, and executes tasks at the top level, such as `<exec>`.
        // Targets of build.xml are still required: only one of the targets in the same line is printed by Ant.
        let mut names = targets.names;
        let help = capture_task_list("ant", &["-p", "-v"])?;
        tasks.extend(parse_project_help(&help).into_iter().filter(|task| names.insert(task.name.clone())));
    }
    Ok(tasks)
}

fn load_targets(build_xml: &Path) -> Result<Targets, Report<KeeperError>> {
    let data = std::fs::read_to_string(build_xml).change_context(KeeperError::InvalidBuildXml)?;
    let file = build_xml.canonicalize().change_context(KeeperError::InvalidBuildXml)?;
    let mut targets = Targets { is_incomplete: has_entities(&data), ..Targets::default() };
    targets.load(build_xml, file, parse_project(&data)?, None);
    Ok(targets)
}

/// Parse the output of `ant -p -v`. Targets with descriptions are in the first section:
///
/// ```text
/// Main targets:
///
///  build    compile the source
///  release  build and upload
/// Other targets:
///
///  init
/// Default target: build
/// ```
fn parse_project_help(output: &str) -> Vec<Task> {
    let output = strip_ansi_codes(output);
    let mut lines = output.lines().skip_while(|line| *line != "Main targets:").skip(1);
    let main_targets: Vec<&str> = lines.by_ref().take_while(|line| *line != "Other targets:").collect();
    let main_targets = main_targets.into_iter().filter_map(|line| line.strip_prefix(' ')?.split_once("  "));
    let other_targets = lines.filter_map(|line| Some((line.strip_prefix(' ')?, "")));
    main_targets
        .chain(other_targets)
        // dependencies are indented if `-d` is in `ANT_ARGS`
        .filter(|(name, _)| !name.starts_with(' ') && !name.is_empty() && !is_internal(name))
        .map(|(name, description)| task!(name, "ant", description.trim()))
        .collect()
}

fn parse_project(xml: &str) -> Result<Project, Report<KeeperError>> {
    serde_xml_rs::from_str(xml).change_context(KeeperError::InvalidBuildXml)
}

pub fn run_task(
    task: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let mut args = vec![];
    args.extend(global_args);
    args.push(task);
    args.extend(task_args);
    run_command("ant", &args, verbose)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Targets of `build.xml`, whose files are written to a temporary directory
    fn load(files: &[(&str, &str)]) -> Targets {
        let dir = tempfile::tempdir().unwrap();
        for (file, content) in files {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        load_targets(&dir.path().join("build.xml")).unwrap()
    }

    fn names(targets: &Targets, hidden: bool) -> Vec<&str> {
        targets.tasks.iter().filter(|task| task.hidden == hidden).map(|task| task.name.as_str()).collect()
    }

    fn describe(tasks: &[Task]) -> Vec<(&str, &str)> {
        tasks.iter().map(|task| (task.name.as_str(), task.description.as_str())).collect()
    }

    #[test]
    fn test_parse_separated_targets() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<project name="demo" default="init">
    <description>demo <b>project</b></description>
    <property name="src" location="src"/>
    <target name="init" description="prepare">
        <echo>init</echo>
    </target>
    <path id="cp">
        <pathelement location="lib"/>
    </path>
    <target name="-check" description="can't be executed by Ant"/>
    <target name="compile" depends="init, -check">
        <property name="mode" value="debug"/>
        <echo>compile</echo>
    </target>
    <extension-point name="ready" depends="compile" description="everything is compiled"/>
    <!-- targets of other projects are not listed -->
    <ant antfile="other.xml"><target name="other"/></ant>
    <target name="dist" depends="ready" description="build dist"/>
</project>"#;
        let targets = load(&[("build.xml", xml)]);
        assert_eq!(
            describe(&targets.tasks),
            [("init", "prepare"), ("compile", ""), ("ready", "everything is compiled"), ("dist", "build dist")]
        );
        assert!(!targets.is_incomplete && names(&targets, true).is_empty());
        // no targets
        let xml = r#"<project name="demo"><property name="src" location="src"/></project>"#;
        assert!(load(&[("build.xml", xml)]).tasks.is_empty());
        assert!(load(&[("build.xml", "<project/>")]).tasks.is_empty());
        assert!(parse_project(r#"<project><target name="a"/>"#).is_err());
    }

    /// Names are those accepted by Ant 1.10.15, and `common.n`, `nested2.n2` and `nested3.n3` don't exist.
    #[test]
    fn test_imported_targets() {
        let targets = load(&[
            (
                "build.xml",
                r#"<project name="main">
                    <import file="common.xml"/>
                    <include file="sub\inc.xml" as="inc"/>
                    <import file="missing.xml" optional="true"/>
                    <target name="over"/>
                </project>"#,
            ),
            (
                "common.xml",
                r#"<project name="common">
                    <target name="shared" description="from common.xml"/>
                    <target name="over"/>
                    <target name="-private"/>
                    <import file="sub/nested.xml"/>
                    <import file="build.xml"/>
                </project>"#,
            ),
            (
                "sub/inc.xml",
                r#"<project name="ignored">
                    <target name="a"/>
                    <target name="-b"/>
                    <import file="nested2.xml"/>
                    <include file="nested3.xml"/>
                    <include file="nested3.xml" as="n3" prefixSeparator="-"/>
                </project>"#,
            ),
            // relative to the file with `<import>`
            ("sub/nested.xml", r#"<project name="nested"><extension-point name="n"/></project>"#),
            ("sub/nested2.xml", r#"<project name="nested2"><target name="n2"/></project>"#),
            ("sub/nested3.xml", r#"<project name="nested3"><target name="n3"/></project>"#),
        ]);
        assert!(!targets.is_incomplete);
        assert_eq!(
            names(&targets, false),
            ["over", "shared", "common.over", "n", "inc.a", "n2", "inc.nested3.n3", "inc.n3-n3"]
        );
        assert_eq!(names(&targets, true), ["common.shared", "common.-private", "nested.n", "inc.-b", "inc.n2"]);
        assert_eq!(describe(&targets.tasks)[1], ("shared", "from common.xml"));
    }

    #[test]
    fn test_imports_resolved_by_ant() {
        let common = r#"<project name="common"><target name="shared"/></project>"#;
        // elements of build.xml, targets besides `build`, and whether Ant is required
        let cases = [
            (r#"<import file="common.xml" as="c"/>"#, &["shared"][..], false),
            (r#"<include file="common.xml"/>"#, &["common.shared"], false),
            (r#"<include file="common.xml" as="x"/><include file="common.xml" as="y"/>"#, &["x.shared", "y.shared"], false),
            // the same file is imported only once
            (r#"<include file="common.xml" as="x"/><import file="common.xml"/>"#, &["x.shared"], false),
            (r#"<import file="build.xml"/>"#, &[], false),
            (r#"<import file="${dir}/common.xml"/>"#, &[], true),
            (r#"<include file="common.xml" as="${name}"/>"#, &[], true),
            (r#"<import><fileset dir="." includes="com*.xml"/></import>"#, &[], true),
            (r#"<import file="common.xml"><url url="http://localhost/a.xml"/></import>"#, &[], true),
            // other imports are still loaded
            (r#"<import file="${dir}/a.xml"/><import file="common.xml"/>"#, &["shared"], true),
            // Ant fails with the reason
            (r#"<import file="missing.xml"/>"#, &[], true),
            (r#"<import file="invalid.xml"/>"#, &[], true),
            (r#"<include file="anonymous.xml"/>"#, &[], true),
            (r#"<include file="build.xml"/>"#, &[], true),
            (r#"<target/><target name="b"/>"#, &["b"], true),
            (r#"<target name="b"><echo>${dir}</echo></target>"#, &["b"], false),
            (r#"<import file="entity.xml"/>"#, &["e"], true),
        ];
        for (elements, expected, is_incomplete) in cases {
            let build_xml = format!(r#"<project name="main"><target name="build"/>{elements}</project>"#);
            let targets = load(&[
                ("build.xml", &build_xml),
                ("common.xml", common),
                ("invalid.xml", "<project>"),
                (
                    "entity.xml",
                    r#"<!DOCTYPE project [<!ENTITY common SYSTEM "common.inc">]><project><target name="e"/>&common;</project>"#,
                ),
                ("anonymous.xml", r#"<project><target name="a"/></project>"#),
            ]);
            assert_eq!(names(&targets, false), [&["build"], expected].concat(), "{elements}");
            assert_eq!(targets.is_incomplete, is_incomplete, "{elements}");
        }
    }

    #[test]
    fn test_parse_project_help() {
        // `ant -p -v` of Ant 1.10.15
        let output = "\
Apache Ant(TM) version 1.10.15 compiled on August 25 2024
parsing buildfile /tmp/demo/build.xml with URI = file:/tmp/demo/build.xml
 [property] Loading Environment env.
Cannot find /tmp/demo/missing.xml imported from /tmp/demo/build.xml

Main targets:

 -init      internal
 hello      say  hi
 my target  with space
 ready      
Other targets:

 -priv
 common.over
 no description
Default target: hello
";
        let expected = [
            ("hello", "say  hi"),
            ("my target", "with space"),
            ("ready", ""),
            ("common.over", ""),
            ("no description", ""),
        ];
        assert_eq!(describe(&parse_project_help(output)), expected);
        assert_eq!(describe(&parse_project_help(&output.replace('\n', "\r\n"))), expected);
        // `-logger org.apache.tools.ant.listener.AnsiColorLogger` in `ANT_ARGS`
        let colored = output.replace("Main targets:", "\x1b[2;35mMain targets:").replace("Default", "\x1b[m\x1b[2;35mDefault");
        assert_eq!(describe(&parse_project_help(&colored)), expected);
        // `-d` in `ANT_ARGS`
        let debug = output.replace(" common.over\n", " common.over\n   depends on: hello, -init\n");
        assert_eq!(describe(&parse_project_help(&debug)), expected);
        assert!(parse_project_help("Main targets:\n\nOther targets:\n\n").is_empty());
    }

    #[test]
    fn test_parse() {
        if let Ok(tasks) = list_tasks() {
            println!("{:?}", tasks);
        }
    }

    #[test]
    fn test_run() {
        if let Ok(output) = run_task("compile", &[], &[], true) {
            let status_code = output.status.code().unwrap_or(0);
            println!("exit code: {}", status_code);
        }
    }
}
