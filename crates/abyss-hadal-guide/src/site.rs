// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What every page of the site carries (which build made it, and that it is pre-alpha), and the
//! component gallery page.

const REPO: &str = "https://github.com/AbyssinianSystems/hadal";

const NOTICE: &str = "<p class=\"notice\">Hadal is pre-alpha. Nothing here is ready for real work, and anything can change.</p>";

/// A page with the notice above it and the build below it. `build` is the schema's: `VERSION+COMMIT`.
pub fn framed(page: &str, build: &str) -> String {
    let (version, commit) = build.split_once('+').unwrap_or((build, "dev"));
    let commit = if commit == "dev" {
        "a local build".into()
    } else {
        format!("commit <a href=\"{REPO}/commit/{commit}\">{}</a>", commit.get(..7).unwrap_or(commit))
    };
    format!("{NOTICE}\n\n{}\n\n<footer>Made with Hadal {version}, {commit}.</footer>\n", page.trim_end())
}

/// A screenshot, linked to its full size. `2x`: it has two pixels per logical one (ADR-037), so it
/// shows at the size it has in the window.
pub fn image(path: &str, alt: &str) -> String {
    let alt = alt.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;");
    format!("<a href=\"{path}\"><img src=\"{path}\" srcset=\"{path} 2x\" alt=\"{alt}\"></a>\n")
}

/// The gallery page, from the names of the images `hadal --gallery` wrote.
pub fn gallery(names: &[String]) -> String {
    let mut out =
        String::from("# Component gallery\n\nThe controls every Hadal app shares, in each of their states, drawn by Hadal itself.\n");
    for n in names {
        let words = n.replace('-', " ");
        let title: String = words.chars().take(1).flat_map(char::to_uppercase).chain(words.chars().skip(1)).collect();
        out.push_str(&format!("\n## {title}\n\n{}", image(&format!("images/gallery/{n}.png"), &title)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_has_the_notice_and_the_commit_it_came_from() {
        let sha = "794d155aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let p = framed("# Hi\n", &format!("0.2.0+{sha}"));
        assert!(p.contains("</p>\n\n# Hi\n\n<footer>Made with Hadal 0.2.0, "), "{p}");
        assert!(p.contains(&format!("/commit/{sha}\">794d155</a>")), "{p}");
        assert!(framed("# Hi\n", "0.2.0+dev").contains("Hadal 0.2.0, a local build."));
    }

    #[test]
    fn the_gallery_shows_each_image_under_its_name() {
        let p = gallery(&["button".into(), "number-field".into()]);
        assert!(p.contains("## Button\n") && p.contains("## Number field\n"), "{p}");
        assert!(p.contains(r#"src="images/gallery/number-field.png""#), "{p}");
    }
}
