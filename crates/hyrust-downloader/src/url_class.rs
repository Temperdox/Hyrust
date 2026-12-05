//! URL classes: recognise a URL, normalise it, find its API form and the
//! next gallery page. Mirrors Hydrus's `URLClass` (serialisable version 15).

use crate::hydrus::{self, HObj, ListEntry};
use crate::strings::{StringConverter, StringMatch, StringProcessor};
use crate::urls::{self, Parsed};
use crate::{DownloaderError, Result};

pub const URL_TYPE_POST: u8 = 0;
pub const URL_TYPE_API: u8 = 1;
pub const URL_TYPE_FILE: u8 = 2;
pub const URL_TYPE_GALLERY: u8 = 3;
pub const URL_TYPE_WATCHABLE: u8 = 4;
pub const URL_TYPE_UNKNOWN: u8 = 5;

pub const GALLERY_INDEX_PATH_COMPONENT: u8 = 0;
pub const GALLERY_INDEX_PARAMETER: u8 = 1;

#[derive(Clone, Debug)]
pub struct DomainMask {
    pub raw_domains: Vec<String>,
    pub domain_regexes: Vec<String>,
    pub match_subdomains: bool,
    pub keep_matched_subdomains: bool,
}

impl DomainMask {
    pub fn single(domain: &str) -> Self {
        Self {
            raw_domains: vec![domain.to_string()],
            domain_regexes: Vec::new(),
            match_subdomains: false,
            keep_matched_subdomains: false,
        }
    }

    pub fn from_hydrus(o: &HObj) -> Result<Self> {
        o.expect(hydrus::T_URL_DOMAIN_MASK, "url domain mask")?;
        let i = &o.info;
        let strings = |v: &serde_json::Value| -> Vec<String> {
            v.as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default()
        };
        let mut raw_domains = strings(hydrus::field(i, 0, "raw domains")?);
        raw_domains.sort();
        let mut domain_regexes = strings(hydrus::field(i, 1, "domain regexes")?);
        domain_regexes.sort();
        Ok(Self {
            raw_domains,
            domain_regexes,
            match_subdomains: hydrus::boolean(
                hydrus::field(i, 2, "match subdomains")?,
                "match subdomains",
            )?,
            keep_matched_subdomains: hydrus::field(i, 3, "keep subdomains")
                .map(|v| v.as_bool().unwrap_or(false))
                .unwrap_or(false),
        })
    }

    fn all_regexes(&self) -> Vec<String> {
        let mut all: Vec<String> = self.domain_regexes.clone();
        all.extend(self.raw_domains.iter().map(|d| regex::escape(d)));
        all.sort();
        all
    }

    /// Longest raw domain or regex, Hydrus's tie-breaker between masks.
    pub fn sorting_complexity(&self) -> usize {
        self.raw_domains
            .iter()
            .chain(self.domain_regexes.iter())
            .map(|s| s.len())
            .max()
            .unwrap_or(10)
    }

    pub fn matches(&self, domain: &str) -> bool {
        let prefix = if self.match_subdomains {
            r"^(.*\.)?"
        } else {
            r"^(www[^\.]*\.)?"
        };
        self.all_regexes().iter().any(|r| {
            crate::strings::compile(&format!("{prefix}{r}$"))
                .map(|re| re.is_match(domain))
                .unwrap_or(false)
        })
    }

    /// Clip a matching host down to the mask's domain unless subdomains are
    /// kept.
    pub fn normalise(&self, domain: &str) -> Result<String> {
        if self.keep_matched_subdomains {
            return Ok(domain.to_string());
        }
        for r in self.all_regexes() {
            if let Ok(re) = crate::strings::compile(&format!("{r}$"))
                && let Some(m) = re.find(domain)
            {
                return Ok(m.as_str().to_string());
            }
        }
        Err(DownloaderError::UrlClass(format!(
            "could not match {domain:?} with this domain mask"
        )))
    }
}

#[derive(Clone, Debug)]
pub struct Parameter {
    pub name: String,
    pub value_match: StringMatch,
    pub is_ephemeral: bool,
    pub default_value: Option<String>,
    pub default_processor: StringProcessor,
}

impl Parameter {
    pub fn from_hydrus(o: &HObj) -> Result<Self> {
        o.expect(
            hydrus::T_URL_CLASS_PARAMETER_FIXED_NAME,
            "url class parameter",
        )?;
        let i = &o.info;
        Ok(Self {
            name: hydrus::string(hydrus::field(i, 0, "name")?, "name")?,
            value_match: StringMatch::from_hydrus(&HObj::from_value(hydrus::field(
                i,
                1,
                "value match",
            )?)?)?,
            is_ephemeral: hydrus::field(i, 2, "ephemeral")
                .map(|v| v.as_bool().unwrap_or(false))
                .unwrap_or(false),
            default_value: hydrus::field(i, 3, "default")
                .ok()
                .and_then(hydrus::opt_string),
            default_processor: match hydrus::field(i, 4, "default processor") {
                Ok(v) if !v.is_null() => StringProcessor::from_hydrus(&HObj::from_value(v)?)?,
                _ => StringProcessor::default(),
            },
        })
    }

    pub fn has_default(&self) -> bool {
        self.default_value.is_some()
    }

    pub fn default_value(&self) -> Option<String> {
        let d = self.default_value.clone()?;
        let processed = self.default_processor.process(std::slice::from_ref(&d));
        Some(processed.into_iter().next().unwrap_or(d))
    }

    pub fn must_be_in_original(&self) -> bool {
        !self.has_default() && !self.is_ephemeral
    }
}

#[derive(Clone, Debug)]
pub struct UrlClass {
    pub key: String,
    pub name: String,
    pub url_type: u8,
    pub preferred_scheme: String,
    pub domain_mask: DomainMask,
    pub alphabetise_get_parameters: bool,
    pub no_more_path_components_than_this: bool,
    pub no_more_parameters_than_this: bool,
    pub keep_extra_parameters_for_server: bool,
    pub can_produce_multiple_files: bool,
    pub should_be_associated_with_files: bool,
    pub keep_fragment: bool,
    pub path_components: Vec<(StringMatch, Option<String>)>,
    pub parameters: Vec<Parameter>,
    pub has_single_value_parameters: bool,
    pub single_value_parameters_match: StringMatch,
    pub header_overrides: Vec<(String, String)>,
    pub api_lookup_converter: StringConverter,
    pub send_referral_url: u8,
    pub referral_url_converter: StringConverter,
    pub gallery_index_type: Option<u8>,
    pub gallery_index_identifier: Option<serde_json::Value>,
    pub gallery_index_delta: i64,
    pub example_url: String,
}

/// Hydrus's own upgrade of a version 14 url class (as in its
/// `_UpdateSerialisableInfo`): the domain was a plain netloc and the first
/// two of nine booleans said whether subdomains match and are kept; version
/// 15 puts all three in a domain mask and keeps the other seven booleans.
fn upgrade_v14(info: &serde_json::Value) -> Result<serde_json::Value> {
    let mut fields = hydrus::array(info, "url class")?.clone();
    let netloc = hydrus::field(info, 3, "netloc")?.clone();
    let old = hydrus::array(hydrus::field(info, 4, "booleans")?, "booleans")?;
    if old.len() != 9 {
        return Err(hydrus::bad(format!("version 14 url class has {} booleans, not 9", old.len())));
    }
    let mask = serde_json::json!([hydrus::T_URL_DOMAIN_MASK, 1, [[netloc], [], old[0], old[1]]]);
    fields[3] = mask;
    fields[4] = serde_json::Value::Array(old[2..].to_vec());
    Ok(serde_json::Value::Array(fields))
}

impl UrlClass {
    pub fn from_hydrus(o: &HObj) -> Result<Self> {
        o.expect(hydrus::T_URL_CLASS, "url class")?;
        let upgraded;
        let i = if o.version == 14 {
            upgraded = upgrade_v14(&o.info)?;
            &upgraded
        } else {
            &o.info
        };
        let booleans = hydrus::array(hydrus::field(i, 4, "booleans")?, "booleans")?;
        let b = |n: usize| {
            booleans
                .get(n)
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false)
        };
        let mut path_components = Vec::new();
        for pc in hydrus::array(hydrus::field(i, 5, "path components")?, "path components")? {
            let pair = hydrus::array(pc, "path component")?;
            path_components.push((
                StringMatch::from_hydrus(&HObj::from_value(&pair[0])?)?,
                pair.get(1).and_then(hydrus::opt_string),
            ));
        }
        let mut parameters = Vec::new();
        for entry in HObj::from_value(hydrus::field(i, 6, "parameters")?)?.list_entries()? {
            if let ListEntry::Object(p) = entry {
                parameters.push(Parameter::from_hydrus(&p)?);
            }
        }
        let header_overrides = hydrus::field(i, 9, "header overrides")?
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|p| p.as_array())
                    .filter(|p| p.len() == 2)
                    .map(|p| {
                        (
                            p[0].as_str().unwrap_or_default().to_string(),
                            p[1].as_str().unwrap_or_default().to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut no_more_parameters_than_this = b(2);
        let mut keep_extra_parameters_for_server = b(3);
        if no_more_parameters_than_this {
            keep_extra_parameters_for_server = false;
        }
        if !b(2) {
            no_more_parameters_than_this = false;
        }
        Ok(Self {
            key: hydrus::string(hydrus::field(i, 0, "key")?, "key")?,
            name: o.name_or("url class"),
            url_type: hydrus::num(hydrus::field(i, 1, "url type")?, "url type")? as u8,
            preferred_scheme: hydrus::string(hydrus::field(i, 2, "scheme")?, "scheme")?,
            domain_mask: DomainMask::from_hydrus(&HObj::from_value(hydrus::field(
                i,
                3,
                "domain mask",
            )?)?)?,
            alphabetise_get_parameters: b(0),
            no_more_path_components_than_this: b(1),
            no_more_parameters_than_this,
            keep_extra_parameters_for_server,
            can_produce_multiple_files: b(4),
            should_be_associated_with_files: b(5),
            keep_fragment: b(6),
            path_components,
            parameters,
            has_single_value_parameters: hydrus::boolean(
                hydrus::field(i, 7, "has single value params")?,
                "has single value params",
            )?,
            single_value_parameters_match: StringMatch::from_hydrus(&HObj::from_value(
                hydrus::field(i, 8, "single value match")?,
            )?)?,
            header_overrides,
            api_lookup_converter: StringConverter::from_hydrus(&HObj::from_value(hydrus::field(
                i,
                10,
                "api converter",
            )?)?)?,
            send_referral_url: hydrus::num(hydrus::field(i, 11, "send referral")?, "send referral")?
                as u8,
            referral_url_converter: StringConverter::from_hydrus(&HObj::from_value(
                hydrus::field(i, 12, "referral converter")?,
            )?)?,
            gallery_index_type: hydrus::field(i, 13, "gallery index type")?
                .as_u64()
                .map(|n| n as u8),
            gallery_index_identifier: Some(
                hydrus::field(i, 14, "gallery index identifier")?.clone(),
            )
            .filter(|v| !v.is_null()),
            gallery_index_delta: hydrus::field(i, 15, "gallery index delta")?
                .as_i64()
                .unwrap_or(1),
            example_url: hydrus::string(hydrus::field(i, 16, "example url")?, "example url")?,
        })
    }

    pub fn is_post(&self) -> bool {
        self.url_type == URL_TYPE_POST
    }

    pub fn is_gallery(&self) -> bool {
        self.url_type == URL_TYPE_GALLERY
    }

    pub fn is_file(&self) -> bool {
        self.url_type == URL_TYPE_FILE
    }

    pub fn is_parsable(&self) -> bool {
        matches!(
            self.url_type,
            URL_TYPE_POST | URL_TYPE_GALLERY | URL_TYPE_WATCHABLE
        )
    }

    pub fn uses_api_url(&self) -> bool {
        self.api_lookup_converter.makes_changes()
    }

    pub fn refers_to_one_file(&self) -> bool {
        self.is_file() || (self.is_post() && !self.can_produce_multiple_files)
    }

    pub fn can_generate_next_gallery_page(&self) -> bool {
        self.is_gallery() && self.gallery_index_type.is_some()
    }

    /// Hydrus's complexity key: classes with more specific rules win.
    pub fn sorting_complexity_key(&self) -> (usize, usize, usize, usize, usize, usize) {
        let len_example = self
            .normalise(&self.example_url, true)
            .map(|u| u.len())
            .unwrap_or(self.example_url.len());
        (
            self.domain_mask.sorting_complexity(),
            self.path_components
                .iter()
                .filter(|(_, d)| d.is_none())
                .count(),
            self.path_components.len(),
            self.parameters.iter().filter(|p| !p.has_default()).count(),
            self.parameters.len(),
            len_example,
        )
    }

    pub fn matches(&self, url: &str) -> bool {
        self.test(url).is_ok()
    }

    pub fn test(&self, url: &str) -> Result<()> {
        let url = urls::ensure_url_is_encoded(url, true);
        let p = urls::parse_url(&url)?;
        if !self.domain_mask.matches(&p.netloc.to_ascii_lowercase()) {
            return Err(DownloaderError::UrlClass(format!(
                "{} did not match the domain mask of {}",
                p.netloc, self.name
            )));
        }
        self.test_path_components(&p.path)?;
        let q = urls::parse_query(&p.query);
        if self.no_more_parameters_than_this {
            for (name, _) in &q.dict {
                if !self.parameters.iter().any(|p| &p.name == name) {
                    return Err(DownloaderError::UrlClass(format!(
                        "unexpected parameter {name:?}"
                    )));
                }
            }
        }
        for param in &self.parameters {
            match q.get(&param.name) {
                None => {
                    if param.must_be_in_original() {
                        return Err(DownloaderError::UrlClass(format!(
                            "{} not found in {:?}",
                            param.name, p.query
                        )));
                    }
                }
                Some(v) => {
                    if let Err(e) = param.value_match.test(v) {
                        return Err(DownloaderError::UrlClass(format!(
                            "problem with {}: {e}",
                            param.name
                        )));
                    }
                }
            }
        }
        if !q.singles.is_empty()
            && !self.has_single_value_parameters
            && self.no_more_parameters_than_this
        {
            return Err(DownloaderError::UrlClass(
                "unexpected single-value parameters".into(),
            ));
        }
        if self.has_single_value_parameters {
            if q.singles.is_empty() {
                return Err(DownloaderError::UrlClass(
                    "expected single-value parameters".into(),
                ));
            }
            for s in &q.singles {
                self.single_value_parameters_match
                    .test(s)
                    .map_err(DownloaderError::UrlClass)?;
            }
        }
        Ok(())
    }

    fn test_path_components(&self, path: &str) -> Result<()> {
        let comps = urls::path_components(path);
        if self.no_more_path_components_than_this && comps.len() > self.path_components.len() {
            return Err(DownloaderError::UrlClass(format!(
                "{path:?} has {} path components, more than the {} allowed",
                comps.len(),
                self.path_components.len()
            )));
        }
        for (index, (m, default)) in self.path_components.iter().enumerate() {
            match comps.get(index) {
                Some(c) => m.test(c).map_err(DownloaderError::UrlClass)?,
                None => {
                    if default.is_none() {
                        return Err(DownloaderError::UrlClass(format!(
                            "{path:?} has {} path components, but {} were expected",
                            comps.len(),
                            self.path_components.len()
                        )));
                    }
                }
            }
        }
        Ok(())
    }

    fn clip_path(&self, comps: &[String], for_server: bool) -> Result<String> {
        let do_clip = self.uses_api_url() || !for_server;
        let flesh_out = comps.len() < self.path_components.len();
        let comps: Vec<String> = if do_clip || flesh_out {
            let mut out = Vec::new();
            for (index, (_, default)) in self.path_components.iter().enumerate() {
                match comps.get(index) {
                    Some(c) => out.push(c.clone()),
                    None => match default {
                        Some(d) => out.push(d.clone()),
                        None => {
                            return Err(DownloaderError::UrlClass(
                                "could not clip path: url too short".into(),
                            ));
                        }
                    },
                }
            }
            out
        } else {
            comps.to_vec()
        };
        Ok(format!("/{}", comps.join("/")))
    }

    fn clip_query(&self, q: &urls::Query, for_server: bool) -> Result<String> {
        let mut dict = q.dict.clone();
        let mut order = q.order.clone();
        let mut names_to_params: Vec<(String, Option<&Parameter>)> = Vec::new();
        let mut remaining: Vec<String> = dict.iter().map(|(k, _)| k.clone()).collect();
        for param in &self.parameters {
            if let Some(pos) = remaining.iter().position(|n| n == &param.name) {
                let name = remaining.remove(pos);
                names_to_params.push((name, Some(param)));
            } else if param.has_default() {
                let value = param.default_value().unwrap_or_default();
                dict.push((param.name.clone(), value));
                order.push(Some(param.name.clone()));
                names_to_params.push((param.name.clone(), Some(param)));
            } else if !param.is_ephemeral {
                return Err(DownloaderError::UrlClass(format!(
                    "could not flesh out query: no default for {}",
                    param.name
                )));
            }
        }
        for name in remaining {
            names_to_params.push((name, None));
        }
        let mut filtered: Vec<(String, String)> = Vec::new();
        for (name, param) in names_to_params {
            match param {
                None => {
                    if !(for_server && self.keep_extra_parameters_for_server) {
                        continue;
                    }
                }
                Some(p) => {
                    if p.is_ephemeral && !for_server {
                        continue;
                    }
                }
            }
            if let Some((_, v)) = dict.iter().find(|(k, _)| k == &name) {
                filtered.push((name, v.clone()));
            }
        }
        let want_singles = self.has_single_value_parameters
            || (for_server && self.keep_extra_parameters_for_server);
        let singles: Vec<String> = if want_singles {
            q.singles.clone()
        } else {
            Vec::new()
        };
        let order_ref = if self.alphabetise_get_parameters {
            None
        } else {
            Some(order.as_slice())
        };
        Ok(urls::build_query(&filtered, &singles, order_ref))
    }

    /// The canonical form of a matching URL. `for_server` keeps what the
    /// site needs (extra parameters, full path); otherwise the URL is
    /// reduced to what identifies the resource.
    pub fn normalise(&self, url: &str, for_server: bool) -> Result<String> {
        let p = urls::parse_url(url)?;
        let comps = urls::path_components(&p.path);
        let q = urls::parse_query(&p.query);
        let out = Parsed {
            scheme: self.preferred_scheme.clone(),
            netloc: self.domain_mask.normalise(&p.netloc.to_ascii_lowercase())?,
            path: self.clip_path(&comps, for_server)?,
            query: self.clip_query(&q, for_server)?,
            fragment: if self.keep_fragment {
                p.fragment
            } else {
                String::new()
            },
        };
        Ok(out.unparse())
    }

    /// The URL to actually request for a post page that has an API form.
    pub fn api_url(&self, url: &str) -> Result<String> {
        let request_url = self.normalise(url, true)?;
        self.api_lookup_converter.convert(&request_url)
    }

    pub fn next_gallery_page(&self, url: &str) -> Result<String> {
        let url = self.normalise(url, true)?;
        let mut p = urls::parse_url(&url)?;
        match self.gallery_index_type {
            Some(GALLERY_INDEX_PATH_COMPONENT) => {
                let idx = self
                    .gallery_index_identifier
                    .as_ref()
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0) as usize;
                let mut comps = urls::path_components(&p.path);
                let current: i64 = comps
                    .get(idx)
                    .ok_or_else(|| {
                        DownloaderError::UrlClass(
                            "not enough path components for the next page".into(),
                        )
                    })?
                    .parse()
                    .map_err(|_| {
                        DownloaderError::UrlClass("page index component was not an integer".into())
                    })?;
                comps[idx] = (current + self.gallery_index_delta).to_string();
                p.path = format!("/{}", comps.join("/"));
            }
            Some(GALLERY_INDEX_PARAMETER) => {
                let name = self
                    .gallery_index_identifier
                    .as_ref()
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("page")
                    .to_string();
                let mut q = urls::parse_query(&p.query);
                let current: i64 = q
                    .get(&name)
                    .ok_or_else(|| {
                        DownloaderError::UrlClass(format!("did not find {name} in parameters"))
                    })?
                    .parse()
                    .map_err(|_| {
                        DownloaderError::UrlClass("page index parameter was not an integer".into())
                    })?;
                q.set(&name, (current + self.gallery_index_delta).to_string());
                let singles = if self.has_single_value_parameters {
                    q.singles.clone()
                } else {
                    Vec::new()
                };
                let order_ref = if self.alphabetise_get_parameters {
                    None
                } else {
                    Some(q.order.as_slice())
                };
                p.query = urls::build_query(&q.dict, &singles, order_ref);
            }
            _ => {
                return Err(DownloaderError::UrlClass(
                    "this url class cannot generate a next page".into(),
                ));
            }
        }
        Ok(p.unparse())
    }
}

/// Sort so the most specific classes come first; ties keep their order, as
/// Python's stable sort does.
pub fn sort_descending_complexity(classes: &mut [UrlClass]) {
    classes.sort_by_cached_key(|c| std::cmp::Reverse(c.sorting_complexity_key()));
}
