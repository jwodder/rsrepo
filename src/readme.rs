use crate::util::RustVersion;
use ghrepo::GHRepo;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;
use thiserror::Error;
use url::Url;
use winnow::{
    Parser,
    ascii::{line_ending, space0, space1},
    combinator::{alt, delimited, opt, preceded, repeat, separated, terminated},
    error::{ModalResult, ParserError},
    seq,
    token::{rest, take_till, take_until},
};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Readme {
    badges: Vec<BadgeLine>,
    pub(crate) links: Vec<Link>,
    pub(crate) text: String,
}

impl Readme {
    pub(crate) fn repostatus(&self) -> Option<Repostatus> {
        for badge in &self.badges {
            if let Some(BadgeKind::Repostatus(rs)) = badge.kind() {
                return Some(rs);
            }
        }
        None
    }

    pub(crate) fn set_repostatus_badge(&mut self, new_badge: Badge) {
        if let Some(BadgeLine::Badge { badge, .. }) = self
            .badges
            .iter_mut()
            .find(|line| matches!(line.kind(), Some(BadgeKind::Repostatus(_))))
        {
            *badge = new_badge;
        } else {
            let pos = self
                .badges
                .iter()
                .position(BadgeLine::is_badge)
                .unwrap_or(0);
            self.badges.insert(pos, new_badge.into());
        }
    }

    pub(crate) fn set_msrv(&mut self, msrv: RustVersion) {
        let url = format!("https://img.shields.io/badge/MSRV-{msrv}-orange");
        if let Some(BadgeLine::Badge { badge, .. }) = self
            .badges
            .iter_mut()
            .find(|line| line.kind() == Some(BadgeKind::Msrv))
        {
            badge.url = url;
        } else {
            let pos = self
                .badges
                .iter()
                .position(|line| line.kind() == Some(BadgeKind::License))
                .unwrap_or_else(|| {
                    self.badges
                        .iter()
                        .rposition(BadgeLine::is_badge)
                        .map_or(0, |i| i + 1)
                });
            self.badges.insert(
                pos,
                Badge {
                    url,
                    alt: "Minimum Supported Rust Version".into(),
                    target: "https://www.rust-lang.org".into(),
                }
                .into(),
            );
        }
    }

    // Returns `true` if changed
    pub(crate) fn ensure_crates_links(&mut self, package: &str, docs: bool) -> bool {
        let mut changed = false;
        let insertion_point = self
            .links
            .iter()
            .position(|lnk| lnk.text == "GitHub")
            .map_or(0, |i| i + 1);
        let crates_index =
            if let Some(i) = self.links.iter().position(|lnk| lnk.text == "crates.io") {
                i
            } else {
                self.links.insert(
                    insertion_point,
                    Link {
                        url: format!("https://crates.io/crates/{package}"),
                        text: "crates.io".into(),
                    },
                );
                changed = true;
                insertion_point
            };
        if docs && !self.links.iter().any(|lnk| lnk.text == "Documentation") {
            self.links.insert(
                crates_index + 1,
                Link {
                    url: format!("https://docs.rs/{package}"),
                    text: "Documentation".into(),
                },
            );
            changed = true;
        }
        changed
    }

    // Returns `true` if changed
    pub(crate) fn ensure_changelog_link(&mut self, repo: &GHRepo, default_branch: &str) -> bool {
        if self.links.iter().any(|lnk| lnk.text == "Changelog") {
            false
        } else {
            self.links.push(Link {
                url: format!("https://github.com/{repo}/blob/{default_branch}/CHANGELOG.md"),
                text: "Changelog".into(),
            });
            true
        }
    }
}

impl FromStr for Readme {
    type Err = ParseReadmeError;

    fn from_str(s: &str) -> Result<Readme, ParseReadmeError> {
        // TODO: Include error details from winnow error
        parse_readme.parse(s).map_err(|_| ParseReadmeError)
    }
}

impl fmt::Display for Readme {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for line in &self.badges {
            match line {
                BadgeLine::Badge { badge, comment } => {
                    writeln!(f, "{badge}{}", comment.as_deref().unwrap_or_default())?;
                }
                BadgeLine::Comment(comment) => writeln!(f, "{comment}")?,
            }
        }
        writeln!(f)?;
        if !self.links.is_empty() {
            let mut first = true;
            for lnk in &self.links {
                if !std::mem::replace(&mut first, false) {
                    write!(f, " | ")?;
                }
                write!(f, "{lnk}")?;
            }
            writeln!(f)?;
            writeln!(f)?;
        }
        write!(f, "{}", self.text)?;
        Ok(())
    }
}

#[derive(Copy, Clone, Debug, Error, Eq, PartialEq)]
#[error("invalid readme")]
pub(crate) struct ParseReadmeError;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(untagged)]
enum BadgeLine {
    Badge {
        #[serde(flatten)]
        badge: Badge,
        #[serde(skip_serializing_if = "Option::is_none")]
        comment: Option<String>,
    },
    Comment(String),
}

impl BadgeLine {
    fn is_badge(&self) -> bool {
        matches!(self, Self::Badge { .. })
    }

    fn kind(&self) -> Option<BadgeKind> {
        match self {
            Self::Badge { badge, .. } => BadgeKind::for_url(&badge.url),
            Self::Comment(_) => None,
        }
    }
}

impl From<Badge> for BadgeLine {
    fn from(badge: Badge) -> Self {
        Self::Badge {
            badge,
            comment: None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Badge {
    pub(crate) url: String,
    pub(crate) alt: String,
    pub(crate) target: String,
}

impl fmt::Display for Badge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[![{}]({})]({})", self.alt, self.url, self.target)
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) enum BadgeKind {
    Repostatus(Repostatus),
    GitHubActions,
    Codecov,
    Msrv,
    License,
}

impl BadgeKind {
    fn for_url(s: &str) -> Option<BadgeKind> {
        let url = Url::parse(s).ok()?;
        match url.domain() {
            Some("www.repostatus.org") => Repostatus::for_url(s).map(BadgeKind::Repostatus),
            Some("github.com") => matches!(
                url.path_segments()?.collect::<Vec<_>>()[..],
                [_, _, "actions", "workflows", _, "badge.svg"]
            )
            .then_some(BadgeKind::GitHubActions),
            Some("codecov.io") => matches!(
                url.path_segments()?.collect::<Vec<_>>()[..],
                [_, _, _, "branch", _, "graph", "badge.svg"]
            )
            .then_some(BadgeKind::Codecov),
            Some("img.shields.io") => {
                if url.path().starts_with("/badge/MSRV-") {
                    Some(BadgeKind::Msrv)
                } else if matches!(
                    url.path_segments()?.collect::<Vec<_>>()[..],
                    [_, "license", _, _]
                ) {
                    Some(BadgeKind::License)
                } else {
                    None
                }
            }
            _ => None,
        }
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) enum Repostatus {
    Abandoned,
    Active,
    Concept,
    Inactive,
    Moved,
    Suspended,
    Unsupported,
    Wip,
}

impl Repostatus {
    pub(crate) fn for_url(url: &str) -> Option<Repostatus> {
        url.strip_prefix("https://www.repostatus.org/badges/latest/")?
            .strip_suffix(".svg")?
            .parse::<Repostatus>()
            .ok()
    }
}

impl FromStr for Repostatus {
    type Err = ParseRepostatusError;

    fn from_str(s: &str) -> Result<Repostatus, ParseRepostatusError> {
        use Repostatus::*;
        match s.to_ascii_lowercase().as_str() {
            "abandoned" => Ok(Abandoned),
            "active" => Ok(Active),
            "concept" => Ok(Concept),
            "inactive" => Ok(Inactive),
            "moved" => Ok(Moved),
            "suspended" => Ok(Suspended),
            "unsupported" => Ok(Unsupported),
            "wip" => Ok(Wip),
            _ => Err(ParseRepostatusError),
        }
    }
}

#[derive(Copy, Clone, Debug, Error, Eq, PartialEq)]
#[error("invalid repostatus status")]
pub(crate) struct ParseRepostatusError;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Link {
    pub(crate) url: String,
    pub(crate) text: String,
}

impl fmt::Display for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}]({})", self.text, self.url)
    }
}

struct Image {
    url: String,
    alt: String,
}

fn parse_readme(input: &mut &str) -> ModalResult<Readme> {
    let badges: Vec<BadgeLine> = terminated(
        repeat(1.., terminated(badge_line, line_ending))
            .verify(|lines: &[BadgeLine]| lines.iter().any(BadgeLine::is_badge)),
        line_ending,
    )
    .parse_next(input)?;
    let (links, text) = if input.lines().next().is_some_and(has_link_separator) {
        seq!(
            separated(1.., link, (space1, '|', space1)),
            _: line_ending,
            _: line_ending,
            rest.map(String::from),
        )
        .parse_next(input)?
    } else {
        (Vec::new(), rest(input).map(String::from)?)
    };
    Ok(Readme {
        badges,
        links,
        text,
    })
}

/// Does `s` match the regex `/[ \t]\|[ \t]/`?
fn has_link_separator(s: &str) -> bool {
    s.match_indices('|')
        .any(|(i, _)| s[..i].ends_with([' ', '\t']) && s[(i + 1)..].starts_with([' ', '\t']))
}

fn badge_line(input: &mut &str) -> ModalResult<BadgeLine> {
    alt((
        (badge, opt(comments)).map(|(badge, comment)| BadgeLine::Badge { badge, comment }),
        comments.map(BadgeLine::Comment),
    ))
    .parse_next(input)
}

fn comments(input: &mut &str) -> ModalResult<String> {
    let comment = (space0, "<!--", take_until(0.., "-->"), "-->", space0);
    repeat::<_, _, (), _, _>(1.., comment)
        .take()
        .map(String::from)
        .parse_next(input)
}

fn badge(input: &mut &str) -> ModalResult<Badge> {
    let (image, url) = (delimited('[', image, ']'), bracketed1('(', ')')).parse_next(input)?;
    Ok(Badge {
        url: image.url,
        alt: image.alt,
        target: url.to_owned(),
    })
}

fn image(input: &mut &str) -> ModalResult<Image> {
    preceded('!', link)
        .map(|lnk| Image {
            alt: lnk.text,
            url: lnk.url,
        })
        .parse_next(input)
}

fn link(input: &mut &str) -> ModalResult<Link> {
    seq! {
        Link {
            text: bracketed1('[', ']').map(String::from),
            url: bracketed1('(', ')').map(String::from),
        }
    }
    .parse_next(input)
}

fn bracketed1<'a, E: ParserError<&'a str>>(
    open: char,
    close: char,
) -> impl Parser<&'a str, &'a str, E> {
    delimited(open, take_till(1.., close), close)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[test]
    fn new_readme() {
        let src = include_str!("testdata/readme/new.md");
        let jsonsrc = include_str!("testdata/readme/new.json");
        let readme = src.parse::<Readme>().unwrap();
        let expected = serde_json::from_str::<Readme>(jsonsrc).unwrap();
        assert_eq!(readme, expected);
        assert_eq!(readme.to_string(), src);
        assert_eq!(readme.repostatus(), Some(Repostatus::Wip));
        let mut iter = readme.badges.into_iter();
        assert_eq!(
            iter.next().and_then(|b| b.kind()),
            Some(BadgeKind::Repostatus(Repostatus::Wip))
        );
        assert_eq!(
            iter.next().and_then(|b| b.kind()),
            Some(BadgeKind::GitHubActions)
        );
        assert_eq!(iter.next().and_then(|b| b.kind()), Some(BadgeKind::Codecov));
        assert_eq!(iter.next().and_then(|b| b.kind()), Some(BadgeKind::Msrv));
        assert_eq!(iter.next().and_then(|b| b.kind()), Some(BadgeKind::License));
        assert_eq!(iter.next(), None);
    }

    #[test]
    fn trailing_comments_survive_badge_updates() {
        let src = concat!(
            "[![Status](https://www.repostatus.org/badges/latest/wip.svg)](status)",
            " <!-- [![Old CI](old.svg)](old) -->\n",
            "[![MSRV](https://img.shields.io/badge/MSRV-1.70-orange)](rust)",
            "  <!-- minimum version --> <!-- keep -->\n\n",
            "Description\n",
        );
        let mut readme = src.parse::<Readme>().unwrap();
        assert_eq!(readme.to_string(), src);
        assert_eq!(readme.repostatus(), Some(Repostatus::Wip));
        readme.set_repostatus_badge(Badge {
            alt: "Status".into(),
            url: "https://www.repostatus.org/badges/latest/active.svg".into(),
            target: "status".into(),
        });
        readme.set_msrv("1.80".parse().unwrap());
        assert_eq!(
            readme.to_string(),
            src.replace("wip", "active").replace("1.70", "1.80")
        );
    }

    #[test]
    fn comments_in_badge_section() {
        let src = concat!(
            "<!-- badges: start -->\n",
            "[![CI](ci.svg)](ci)\n",
            "<!--\n",
            "[![Status](https://www.repostatus.org/badges/latest/wip.svg)](status)\n",
            "-->\n",
            "[![MSRV](https://img.shields.io/badge/MSRV-1.70-orange)](rust)\n",
            "<!-- badges: end -->\n\n",
            "[GitHub](repo) | [Issues](issues)\n\n",
            "Project description\n",
        );
        let mut readme = src.parse::<Readme>().unwrap();
        assert_eq!(readme.to_string(), src);
        assert_eq!(readme.repostatus(), None);
        assert_eq!(readme.links.len(), 2);
        readme.set_msrv("1.80".parse().unwrap());
        assert_eq!(readme.to_string(), src.replace("1.70", "1.80"));
    }

    #[test]
    fn insert_badges_between_comments() {
        let src = concat!(
            "<!-- badges: start -->\n",
            "[![CI](ci.svg)](ci)\n",
            "<!-- badges: end -->\n\n",
            "Description\n",
        );
        let mut readme = src.parse::<Readme>().unwrap();
        readme.set_repostatus_badge(Badge {
            alt: "Status".into(),
            url: "https://www.repostatus.org/badges/latest/active.svg".into(),
            target: "status".into(),
        });
        readme.set_msrv("1.80".parse().unwrap());
        let expected = concat!(
            "<!-- badges: start -->\n",
            "[![Status](https://www.repostatus.org/badges/latest/active.svg)](status)\n",
            "[![CI](ci.svg)](ci)\n",
            "[![Minimum Supported Rust Version](https://img.shields.io/badge/MSRV-1.80-orange)](https://www.rust-lang.org)\n",
            "<!-- badges: end -->\n\n",
            "Description\n",
        );
        assert_eq!(readme.to_string(), expected);
    }

    #[rstest]
    #[case("<!-- no badges -->\n\nDescription\n")]
    #[case("[![CI](ci.svg)](ci)\n<!-- not closed\n\nDescription\n")]
    #[case("[![CI](ci.svg)](ci)\n<!-- comment --> garbage\n\nDescription\n")]
    fn invalid_badge_comments(#[case] src: &str) {
        assert_eq!(src.parse::<Readme>(), Err(ParseReadmeError));
    }

    #[test]
    fn with_crates_readme() {
        let src = include_str!("testdata/readme/with-crates.md");
        let jsonsrc = include_str!("testdata/readme/with-crates.json");
        let readme = src.parse::<Readme>().unwrap();
        let expected = serde_json::from_str::<Readme>(jsonsrc).unwrap();
        assert_eq!(readme, expected);
        assert_eq!(readme.to_string(), src);
        assert_eq!(readme.repostatus(), Some(Repostatus::Wip));
    }

    #[test]
    fn active_readme() {
        let src = include_str!("testdata/readme/active.md");
        let jsonsrc = include_str!("testdata/readme/active.json");
        let readme = src.parse::<Readme>().unwrap();
        let expected = serde_json::from_str::<Readme>(jsonsrc).unwrap();
        assert_eq!(readme, expected);
        assert_eq!(readme.to_string(), src);
        assert_eq!(readme.repostatus(), Some(Repostatus::Active));
    }

    #[test]
    fn no_links_readme() {
        let src = include_str!("testdata/readme/no-links.md");
        let jsonsrc = include_str!("testdata/readme/no-links.json");
        let readme = src.parse::<Readme>().unwrap();
        let expected = serde_json::from_str::<Readme>(jsonsrc).unwrap();
        assert_eq!(readme, expected);
        assert_eq!(readme.to_string(), src);
        assert_eq!(readme.repostatus(), Some(Repostatus::Concept));
    }

    #[test]
    fn set_repostatus_badge() {
        let mut readme = include_str!("testdata/readme/new.md")
            .parse::<Readme>()
            .unwrap();
        let expected = include_str!("testdata/readme/active.md");
        readme.set_repostatus_badge(Badge {
            alt: "Project Status: Active – The project has reached a stable, usable state and is being actively developed.".into(),
            url: "https://www.repostatus.org/badges/latest/active.svg".into(),
            target: "https://www.repostatus.org/#active".into(),
        });
        assert_eq!(readme.to_string(), expected);
    }

    #[test]
    fn ensure_crates_links() {
        let mut readme = include_str!("testdata/readme/new.md")
            .parse::<Readme>()
            .unwrap();
        let expected = include_str!("testdata/readme/with-crates.md");
        assert!(readme.ensure_crates_links("foobar", true));
        assert_eq!(readme.to_string(), expected);
        assert!(!readme.ensure_crates_links("foobar", true));
        assert_eq!(readme.to_string(), expected);
    }

    #[test]
    fn ensure_crates_links_no_prior_links() {
        let mut readme = include_str!("testdata/readme/no-links.md")
            .parse::<Readme>()
            .unwrap();
        let expected = include_str!("testdata/readme/crates-only.md");
        assert!(readme.ensure_crates_links("foobar", true));
        assert_eq!(readme.to_string(), expected);
        assert!(!readme.ensure_crates_links("foobar", true));
        assert_eq!(readme.to_string(), expected);
    }

    #[rstest]
    #[case(
        "https://www.repostatus.org/badges/latest/wip.svg",
        Some(BadgeKind::Repostatus(Repostatus::Wip))
    )]
    #[case(
        "https://github.com/rs.test/foobar/actions/workflows/test.yml/badge.svg",
        Some(BadgeKind::GitHubActions)
    )]
    #[case(
        "https://codecov.io/gh/rs.test/foobar/branch/master/graph/badge.svg",
        Some(BadgeKind::Codecov)
    )]
    #[case("https://img.shields.io/badge/MSRV-1.69-orange", Some(BadgeKind::Msrv))]
    #[case(
        "https://img.shields.io/github/license/rs.test/foobar.svg",
        Some(BadgeKind::License)
    )]
    #[case("https://docs.rs/rs.test/badge.svg", None)]
    fn badge_kind_for_url(#[case] url: &str, #[case] kind: Option<BadgeKind>) {
        assert_eq!(BadgeKind::for_url(url), kind);
    }

    #[rstest]
    #[case(
        "https://www.repostatus.org/badges/latest/abandoned.svg",
        Some(Repostatus::Abandoned)
    )]
    #[case(
        "https://www.repostatus.org/badges/latest/active.svg",
        Some(Repostatus::Active)
    )]
    #[case(
        "https://www.repostatus.org/badges/latest/concept.svg",
        Some(Repostatus::Concept)
    )]
    #[case(
        "https://www.repostatus.org/badges/latest/inactive.svg",
        Some(Repostatus::Inactive)
    )]
    #[case(
        "https://www.repostatus.org/badges/latest/moved.svg",
        Some(Repostatus::Moved)
    )]
    #[case(
        "https://www.repostatus.org/badges/latest/suspended.svg",
        Some(Repostatus::Suspended)
    )]
    #[case(
        "https://www.repostatus.org/badges/latest/unsupported.svg",
        Some(Repostatus::Unsupported)
    )]
    #[case(
        "https://www.repostatus.org/badges/latest/wip.svg",
        Some(Repostatus::Wip)
    )]
    #[case("https://img.shields.io/badge/MSRV-1.69-orange", None)]
    fn repostatus_for_url(#[case] url: &str, #[case] status: Option<Repostatus>) {
        assert_eq!(Repostatus::for_url(url), status);
    }

    #[rstest]
    #[case("foo | bar", true)]
    #[case("foo\t| bar", true)]
    #[case("foo |\tbar", true)]
    #[case("foo\t|\tbar", true)]
    #[case("foo| bar", false)]
    #[case("foo|bar", false)]
    #[case("foo |bar", false)]
    #[case("foo\x0C| bar", false)]
    #[case("foo |\x0Cbar", false)]
    fn test_has_link_separator(#[case] s: &str, #[case] yes: bool) {
        assert_eq!(has_link_separator(s), yes);
    }
}
