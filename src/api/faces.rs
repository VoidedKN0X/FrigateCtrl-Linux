// SPDX-License-Identifier: GPL-3.0-only
//! Frigate's face library (Faces.kt; Frigate 0.16 and newer): reading `/api/faces` and the requests
//! that change it. Names and file names come from the server and go back into request paths, so both
//! are checked before use.

use anyhow::{Result, anyhow};
use reqwest::Method;
use serde_json::{Value, json};

use super::{api, enc};

/// The folder Frigate keeps unrecognised faces in; it comes back from `/api/faces` like a person.
pub const TRAIN: &str = "train";

/// One person: a name and the pictures the server learnt it from.
#[derive(Clone, Debug, PartialEq)]
pub struct Person {
    pub name: String,
    pub images: Vec<String>,
}

/// A face Frigate saw and tried to recognise. `guess` and `score` are what it made of it at the time.
#[derive(Clone, Debug, PartialEq)]
pub struct Attempt {
    pub file: String,
    pub time: Option<f64>,
    pub guess: Option<String>,
    pub score: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Library {
    pub people: Vec<Person>,
    pub attempts: Vec<Attempt>,
}

impl Library {
    pub fn person(&self, name: &str) -> Option<&Person> {
        self.people.iter().find(|p| p.name == name)
    }
}

fn plain(s: &str) -> bool {
    !s.chars().any(|c| matches!(c, '/' | '\\' | '#' | '?' | '%') || c.is_control())
}

/// A name the server may use as a folder: no path characters, not the reserved folder, a sensible length.
pub fn name_ok(name: &str) -> bool {
    !name.is_empty() && name.chars().count() <= 64 && name == name.trim() && ![TRAIN, ".", ".."].contains(&name) && plain(name)
}

/// A picture's file name as the server lists it: one path segment with a picture extension.
fn file_ok(file: &str) -> bool {
    let low = file.to_lowercase();
    (5..=200).contains(&file.chars().count()) && !file.starts_with('.') && plain(file) && [".webp", ".png", ".jpg", ".jpeg"].iter().any(|e| low.ends_with(e))
}

/// Frigate writes `<event id>-<time>-<guess>-<score>.webp`, where the event id is itself
/// `<time>-<letters>` and the guess is "unknown" when it recognised nobody. A name in another form is
/// still an attempt, just without those details.
fn attempt(file: &str) -> Attempt {
    let number = |s: &str| (!s.is_empty() && s.chars().all(|c| c.is_ascii_digit() || c == '.')).then(|| s.parse::<f64>().ok()).flatten();
    let details = || {
        let stem = file.rsplit_once('.')?.0;
        let mut p = stem.splitn(4, '-');
        number(p.next()?)?;
        p.next().filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric()))?;
        let time = number(p.next()?)?;
        let (guess, score) = p.next()?.rsplit_once('-').filter(|(g, _)| !g.is_empty())?;
        Some((time, guess.to_string(), number(score)?))
    };
    let d = details();
    Attempt {
        file: file.to_string(),
        time: d.as_ref().map(|d| d.0),
        guess: d.as_ref().map(|d| d.1.clone()).filter(|g| g != "unknown" && name_ok(g)),
        score: d.map(|d| d.2).filter(|s| (0.0..=1.0).contains(s)),
    }
}

/// `/api/faces` (folder name to file names): people by name, newest attempts first.
fn parse(v: &Value) -> Library {
    let mut lib = Library::default();
    for (name, files) in v.as_object().into_iter().flatten() {
        let Some(files) = files.as_array() else { continue };
        let mut files: Vec<String> = files.iter().filter_map(|f| f.as_str()).filter(|f| file_ok(f)).map(str::to_string).collect();
        if name == TRAIN {
            lib.attempts = files.iter().map(|f| attempt(f)).collect();
        } else if name_ok(name) {
            files.sort();
            lib.people.push(Person { name: name.clone(), images: files });
        }
    }
    lib.people.sort_by_key(|p| p.name.to_lowercase());
    lib.attempts.sort_by(|a, b| b.time.unwrap_or(0.0).total_cmp(&a.time.unwrap_or(0.0)).then_with(|| a.file.cmp(&b.file)));
    lib
}

/// Where the server serves a person's picture (or, with [TRAIN], an attempt); None for a name or file
/// it shouldn't be asked for.
pub fn image(folder: &str, file: &str) -> Option<String> {
    ((folder == TRAIN || name_ok(folder)) && file_ok(file)).then(|| format!("/clips/faces/{}/{}", enc(folder), enc(file)))
}

fn checked(name: &str) -> Result<String> {
    if name_ok(name) { Ok(enc(name)) } else { Err(anyhow!("not a usable name")) }
}

pub async fn library() -> Result<Library> {
    Ok(parse(&api().get_json("/api/faces").await?))
}

/// Adds a person without pictures yet.
pub async fn create(name: &str) -> Result<()> {
    api().call(Method::POST, &format!("/api/faces/{}/create", checked(name)?), None).await.map(|_| ())
}

pub async fn rename(old: &str, new: &str) -> Result<()> {
    checked(new)?;
    api().call(Method::PUT, &format!("/api/faces/{}/rename", checked(old)?), Some(json!({ "new_name": new }))).await.map(|_| ())
}

/// Deletes pictures of `folder` (all of them removes the person), or attempts when it is [TRAIN].
pub async fn delete(folder: &str, files: &[String]) -> Result<()> {
    let ids: Vec<&String> = files.iter().filter(|f| file_ok(f)).collect();
    if ids.is_empty() {
        return Ok(());
    }
    let folder = if folder == TRAIN { TRAIN.to_string() } else { checked(folder)? };
    api().call(Method::POST, &format!("/api/faces/{folder}/delete"), Some(json!({ "ids": ids }))).await.map(|_| ())
}

/// Says the attempt `file` is `name`: Frigate adds the picture to that person and learns from it.
pub async fn classify(file: &str, name: &str) -> Result<()> {
    if !file_ok(file) {
        return Err(anyhow!("not a usable file"));
    }
    api().call(Method::POST, &format!("/api/faces/train/{}/classify", checked(name)?), Some(json!({ "training_file": file }))).await.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_library() {
        let lib = parse(&json!({
            "bob": ["b.webp", "a.webp", "notes.txt"],
            "Alice": ["alice_1718000000.5.webp"],
            "train": ["1718000000.123456-abc123-1718000010.5-alice-0.92.webp", "1718000100.654321-def456-1718000110.25-unknown-0.0.webp", "odd-name.webp"],
            "../etc": ["x.webp"],
            "odd": null,
        }));
        assert_eq!(lib.people.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Alice", "bob"]);
        assert_eq!(lib.person("bob").unwrap().images, ["a.webp", "b.webp"]);
        assert_eq!(lib.attempts.len(), 3);
        assert_eq!((lib.attempts[0].guess.as_deref(), lib.attempts[0].score), (None, Some(0.0)));
        assert_eq!((lib.attempts[1].guess.as_deref(), lib.attempts[1].score, lib.attempts[1].time), (Some("alice"), Some(0.92), Some(1718000010.5)));
        // A file in another form is still listed, last, without details.
        assert_eq!(lib.attempts[2], Attempt { file: "odd-name.webp".into(), time: None, guess: None, score: None });
        assert_eq!(parse(&Value::Null), Library::default());
        assert_eq!(attempt("1718000000.123456-abc123-1718000010.5-anne-marie-0.71.webp").guess.as_deref(), Some("anne-marie"));
    }

    #[test]
    fn names_and_files_that_could_leave_the_folder_are_refused() {
        let long = "x".repeat(65);
        for bad in ["", " ", "train", "..", ".", "a/b", "a\\b", "x?y", "x#y", "50%", " alice", "alice ", "a\nb", &long] {
            assert!(!name_ok(bad) && checked(bad).is_err(), "{bad}");
        }
        for good in ["alice", "Anne-Marie", "José", "mr smith", "o'neil"] {
            assert!(name_ok(good), "{good}");
        }
        for bad in ["", "a.txt", "../a.webp", "a/b.webp", ".webp", ".hidden.webp", "a?.webp", "a\\b.jpg"] {
            assert!(!file_ok(bad), "{bad}");
        }
        assert_eq!(image("alice", "../../config.yml"), None);
        assert_eq!(image("../alice", "a.webp"), None);
        assert_eq!(image("mr smith", "a b.webp").as_deref(), Some("/clips/faces/mr%20smith/a%20b.webp"));
        assert_eq!(image(TRAIN, "x-1.webp").as_deref(), Some("/clips/faces/train/x-1.webp"));
        assert_eq!(checked("José").unwrap(), "Jos%C3%A9");
    }
}
