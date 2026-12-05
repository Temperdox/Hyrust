//! Gallery URL generators: a query string becomes the first gallery page.

use crate::hydrus::{self, HObj};
use crate::urls;
use crate::{DownloaderError, Result};

#[derive(Clone, Debug)]
pub struct Gug {
    pub key: String,
    pub name: String,
    pub url_template: String,
    pub replacement_phrase: String,
    pub search_terms_separator: String,
    pub initial_search_text: String,
    pub example_search_text: String,
}

impl Gug {
    pub fn from_hydrus(o: &HObj) -> Result<Self> {
        o.expect(hydrus::T_GUG, "gallery url generator")?;
        let i = &o.info;
        Ok(Self {
            key: hydrus::string(hydrus::field(i, 0, "key")?, "key")?,
            name: o.name_or("gug"),
            url_template: hydrus::string(hydrus::field(i, 1, "template")?, "template")?,
            replacement_phrase: hydrus::string(hydrus::field(i, 2, "replacement")?, "replacement")?,
            search_terms_separator: hydrus::string(hydrus::field(i, 3, "separator")?, "separator")?,
            initial_search_text: hydrus::string(
                hydrus::field(i, 4, "initial text")?,
                "initial text",
            )?,
            example_search_text: hydrus::string(hydrus::field(i, 5, "example")?, "example")?,
        })
    }

    pub fn generate(&self, query_text: &str) -> Result<String> {
        if self.replacement_phrase.is_empty() {
            return Err(DownloaderError::Gug("no replacement phrase".into()));
        }
        if !self.url_template.contains(&self.replacement_phrase) {
            return Err(DownloaderError::Gug(
                "replacement phrase not in url template".into(),
            ));
        }
        let terms: Vec<&str> = query_text.split(' ').collect();
        let into_params = match self.url_template.split_once('?') {
            Some((_, second)) => second.contains(&self.replacement_phrase),
            None => false,
        };
        let encoded: Vec<String> = terms
            .iter()
            .map(|t| {
                if into_params {
                    urls::ensure_component_is_encoded(t, "")
                } else {
                    urls::ensure_path_component_is_encoded(t)
                }
            })
            .collect();
        let phrase = encoded.join(&self.search_terms_separator);
        let url = self.url_template.replace(&self.replacement_phrase, &phrase);
        Ok(urls::ensure_url_is_encoded(&url, true))
    }

    pub fn example_url(&self) -> Result<String> {
        self.generate(&self.example_search_text)
    }
}

/// A gallery URL generator that fans out to several others.
#[derive(Clone, Debug)]
pub struct NestedGug {
    pub key: String,
    pub name: String,
    pub initial_search_text: String,
    pub gug_keys_and_names: Vec<(String, String)>,
}

impl NestedGug {
    pub fn from_hydrus(o: &HObj) -> Result<Self> {
        o.expect(hydrus::T_NESTED_GUG, "nested gallery url generator")?;
        let i = &o.info;
        let pairs = hydrus::array(
            hydrus::field(i, 2, "gug keys and names")?,
            "gug keys and names",
        )?
        .iter()
        .filter_map(|p| p.as_array())
        .filter(|p| p.len() == 2)
        .map(|p| {
            (
                p[0].as_str().unwrap_or_default().to_string(),
                p[1].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
        Ok(Self {
            key: hydrus::string(hydrus::field(i, 0, "key")?, "key")?,
            name: o.name_or("nested gug"),
            initial_search_text: hydrus::string(
                hydrus::field(i, 1, "initial text")?,
                "initial text",
            )?,
            gug_keys_and_names: pairs,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_gallery_urls() {
        let g = Gug::from_hydrus(
            &HObj::from_value(&serde_json::json!([
                69,
                "e926 tag search",
                1,
                [
                    "ab",
                    "https://e926.net/posts/?page=1&tags=%tags%",
                    "%tags%",
                    " ",
                    "search tags",
                    "blue_eyes blonde_hair"
                ]
            ]))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            g.generate("rating:safe 6+girls").unwrap(),
            "https://e926.net/posts/?page=1&tags=rating%3Asafe%206%2Bgirls"
        );
        assert_eq!(
            g.example_url().unwrap(),
            "https://e926.net/posts/?page=1&tags=blue_eyes%20blonde_hair"
        );
        let path = Gug {
            key: String::new(),
            name: String::new(),
            url_template: "https://inkbunny.net/gallery/%artist%/1".into(),
            replacement_phrase: "%artist%".into(),
            search_terms_separator: " ".into(),
            initial_search_text: String::new(),
            example_search_text: String::new(),
        };
        assert_eq!(
            path.generate("Watsup").unwrap(),
            "https://inkbunny.net/gallery/Watsup/1"
        );
    }
}
