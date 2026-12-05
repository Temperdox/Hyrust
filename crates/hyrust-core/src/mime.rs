//! File type enumeration.
//!
//! Numeric values are identical to Hydrus's `HydrusConstants.py` (software
//! version 697) so that a migrated `files_info.mime` column maps directly.
//! Ids 91 to 99 are unused by Hydrus and are kept free here as well.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Broad class of a mime type, used for thumbnail and search decisions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MimeGroup {
    Image,
    Animation,
    Video,
    Audio,
    Application,
    ImageProject,
    Archive,
    /// Container formats whose exact type needs deeper inspection.
    Undetermined,
    /// Hydrus-internal and placeholder classes.
    Internal,
    Unknown,
}

impl MimeGroup {
    pub fn name(self) -> &'static str {
        match self {
            MimeGroup::Image => "image",
            MimeGroup::Animation => "animation",
            MimeGroup::Video => "video",
            MimeGroup::Audio => "audio",
            MimeGroup::Application => "application",
            MimeGroup::ImageProject => "image project",
            MimeGroup::Archive => "archive",
            MimeGroup::Undetermined => "undetermined",
            MimeGroup::Internal => "internal",
            MimeGroup::Unknown => "unknown",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "image" | "images" => MimeGroup::Image,
            "animation" | "animations" => MimeGroup::Animation,
            "video" | "videos" => MimeGroup::Video,
            "audio" => MimeGroup::Audio,
            "application" | "applications" => MimeGroup::Application,
            "image project" | "project" | "projects" => MimeGroup::ImageProject,
            "archive" | "archives" => MimeGroup::Archive,
            _ => return None,
        })
    }
}

macro_rules! mimes {
    ($( $variant:ident = $id:literal, $mt:literal, $ext:literal, $group:ident; )*) => {
        /// A concrete file type. Discriminants match Hydrus.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[repr(u16)]
        pub enum Mime {
            $( $variant = $id, )*
        }

        impl Mime {
            pub const ALL: &'static [Mime] = &[ $( Mime::$variant, )* ];

            pub const fn hydrus_id(self) -> u16 {
                self as u16
            }

            pub fn from_hydrus_id(id: u16) -> Option<Mime> {
                match id {
                    $( $id => Some(Mime::$variant), )*
                    _ => None,
                }
            }

            /// IANA-style mime string, or a Hydrus placeholder for internal types.
            pub const fn mime_type(self) -> &'static str {
                match self {
                    $( Mime::$variant => $mt, )*
                }
            }

            /// Canonical extension without the leading dot. Empty when none applies.
            pub const fn extension(self) -> &'static str {
                match self {
                    $( Mime::$variant => $ext, )*
                }
            }

            pub const fn group(self) -> MimeGroup {
                match self {
                    $( Mime::$variant => MimeGroup::$group, )*
                }
            }
        }
    };
}

mimes! {
    ApplicationHydrusClientCollection = 0, "collection", "collection", Internal;
    ImageJpeg = 1, "image/jpeg", "jpg", Image;
    ImagePng = 2, "image/png", "png", Image;
    AnimationGif = 3, "image/gif", "gif", Animation;
    ImageBmp = 4, "image/bmp", "bmp", Image;
    ApplicationFlash = 5, "application/x-shockwave-flash", "swf", Application;
    ApplicationYaml = 6, "application/x-yaml", "yaml", Internal;
    ImageIcon = 7, "image/x-icon", "ico", Image;
    TextHtml = 8, "text/html", "html", Internal;
    VideoFlv = 9, "video/x-flv", "flv", Video;
    ApplicationPdf = 10, "application/pdf", "pdf", Application;
    ApplicationZip = 11, "application/zip", "zip", Archive;
    ApplicationHydrusEncryptedZip = 12, "application/hydrus-encrypted-zip", "zip.encrypted", Internal;
    AudioMp3 = 13, "audio/mp3", "mp3", Audio;
    VideoMp4 = 14, "video/mp4", "mp4", Video;
    AudioOgg = 15, "audio/ogg", "ogg", Audio;
    AudioFlac = 16, "audio/flac", "flac", Audio;
    AudioWma = 17, "audio/x-ms-wma", "wma", Audio;
    VideoWmv = 18, "video/x-ms-wmv", "wmv", Video;
    UndeterminedWm = 19, "", "", Undetermined;
    VideoMkv = 20, "video/x-matroska", "mkv", Video;
    VideoWebm = 21, "video/webm", "webm", Video;
    ApplicationJson = 22, "application/json", "json", Internal;
    AnimationApng = 23, "image/apng", "png", Animation;
    UndeterminedPng = 24, "", "", Undetermined;
    VideoMpeg = 25, "video/mpeg", "mpeg", Video;
    VideoMov = 26, "video/quicktime", "mov", Video;
    VideoAvi = 27, "video/x-msvideo", "avi", Video;
    ApplicationHydrusUpdateDefinitions = 28, "application/hydrus-update-definitions", "", Internal;
    ApplicationHydrusUpdateContent = 29, "application/hydrus-update-content", "", Internal;
    TextPlain = 30, "text/plain", "txt", Internal;
    ApplicationRar = 31, "application/vnd.rar", "rar", Archive;
    Application7z = 32, "application/x-7z-compressed", "7z", Archive;
    ImageWebp = 33, "image/webp", "webp", Image;
    ImageTiff = 34, "image/tiff", "tiff", Image;
    ApplicationPsd = 35, "image/vnd.adobe.photoshop", "psd", ImageProject;
    AudioM4a = 36, "audio/mp4", "m4a", Audio;
    VideoRealmedia = 37, "video/vnd.rn-realvideo", "rm", Video;
    AudioRealmedia = 38, "audio/vnd.rn-realaudio", "ra", Audio;
    AudioTrueaudio = 39, "audio/x-tta", "tta", Audio;
    GeneralAudio = 40, "audio", "", Internal;
    GeneralImage = 41, "image", "", Internal;
    GeneralVideo = 42, "video", "", Internal;
    GeneralApplication = 43, "application", "", Internal;
    GeneralAnimation = 44, "animation", "", Internal;
    ApplicationClip = 45, "application/clip", "clip", ImageProject;
    AudioWave = 46, "audio/x-wav", "wav", Audio;
    VideoOgv = 47, "video/ogg", "ogv", Video;
    AudioMkv = 48, "audio/x-matroska", "mkv", Audio;
    AudioMp4 = 49, "audio/mp4", "mp4", Audio;
    UndeterminedMp4 = 50, "", "", Undetermined;
    ApplicationCbor = 51, "application/cbor", "", Internal;
    ApplicationWindowsExe = 52, "application/octet-stream", "exe", Internal;
    AudioWavpack = 53, "audio/wavpack", "wv", Audio;
    ApplicationSai2 = 54, "application/sai2", "sai2", ImageProject;
    ApplicationKrita = 55, "application/x-krita", "kra", ImageProject;
    ImageSvg = 56, "image/svg+xml", "svg", ImageProject;
    ApplicationXcf = 57, "image/x-xcf", "xcf", ImageProject;
    ApplicationGzip = 58, "application/gzip", "gz", Archive;
    GeneralApplicationArchive = 59, "archive", "", Internal;
    GeneralImageProject = 60, "image project file", "", Internal;
    ImageHeif = 61, "image/heif", "heif", Image;
    ImageHeifSequence = 62, "image/heif-sequence", "heifs", Animation;
    ImageHeic = 63, "image/heic", "heic", Image;
    ImageHeicSequence = 64, "image/heic-sequence", "heics", Animation;
    ImageAvif = 65, "image/avif", "avif", Image;
    ImageAvifSequence = 66, "image/avif-sequence", "avifs", Animation;
    UndeterminedGif = 67, "", "", Undetermined;
    ImageGif = 68, "image/gif", "gif", Image;
    ApplicationProcreate = 69, "application/x-procreate", "procreate", ImageProject;
    ImageQoi = 70, "image/qoi", "qoi", Image;
    ApplicationEpub = 71, "application/epub+zip", "epub", Application;
    ApplicationDjvu = 72, "image/vnd.djvu", "djvu", Application;
    ApplicationCbz = 73, "application/vnd.comicbook+zip", "cbz", Archive;
    AnimationUgoira = 74, "application/zip", "zip", Animation;
    ApplicationRtf = 75, "application/rtf", "rtf", Application;
    ApplicationDocx = 76, "application/vnd.openxmlformats-officedocument.wordprocessingml.document", "docx", Application;
    ApplicationXlsx = 77, "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", "xlsx", Application;
    ApplicationPptx = 78, "application/vnd.openxmlformats-officedocument.presentationml.presentation", "pptx", Application;
    UndeterminedOle = 79, "application/x-ole-storage", "", Undetermined;
    ApplicationDoc = 80, "application/msword", "doc", Application;
    ApplicationXls = 81, "application/vnd.ms-excel", "xls", Application;
    ApplicationPpt = 82, "application/vnd.ms-powerpoint", "ppt", Application;
    AnimationWebp = 83, "image/webp", "webp", Animation;
    UndeterminedWebp = 84, "", "", Undetermined;
    ImageJxl = 85, "image/jxl", "jxl", Image;
    ApplicationPaintDotNet = 86, "application/x-paintnet", "pdn", ImageProject;
    UndeterminedJxl = 87, "", "", Undetermined;
    AnimationJxl = 88, "image/jxl", "jxl", Animation;
    ImageOpenraster = 89, "image/openraster", "ora", ImageProject;
    GeneralFile = 90, "file", "", Internal;
    ApplicationOctetStream = 100, "application/octet-stream", "bin", Unknown;
    ApplicationUnknown = 101, "unknown filetype", "", Unknown;
}

impl Mime {
    /// Resolve a mime string to the most useful concrete type.
    ///
    /// Several Hydrus types share a mime string (static and animated gif,
    /// webp and jxl; zip and ugoira). The static or plain variant wins here;
    /// the media crate refines to the animated variant after sniffing.
    pub fn from_mime_type(mime_type: &str) -> Option<Mime> {
        let preferred = match mime_type {
            "image/gif" => Some(Mime::ImageGif),
            "image/webp" => Some(Mime::ImageWebp),
            "image/jxl" => Some(Mime::ImageJxl),
            "image/png" => Some(Mime::ImagePng),
            "audio/mp4" => Some(Mime::AudioM4a),
            "application/zip" => Some(Mime::ApplicationZip),
            "application/octet-stream" => Some(Mime::ApplicationOctetStream),
            _ => None,
        };
        preferred.or_else(|| {
            Mime::ALL
                .iter()
                .copied()
                .find(|m| !m.mime_type().is_empty() && m.mime_type() == mime_type)
        })
    }

    /// Resolve by extension (with or without a leading dot).
    pub fn from_extension(ext: &str) -> Option<Mime> {
        let ext = ext.trim_start_matches('.').to_ascii_lowercase();
        let preferred = match ext.as_str() {
            "jpg" | "jpeg" => Some(Mime::ImageJpeg),
            "gif" => Some(Mime::ImageGif),
            "webp" => Some(Mime::ImageWebp),
            "jxl" => Some(Mime::ImageJxl),
            "png" => Some(Mime::ImagePng),
            "mp4" => Some(Mime::VideoMp4),
            "mkv" => Some(Mime::VideoMkv),
            "zip" => Some(Mime::ApplicationZip),
            "tif" => Some(Mime::ImageTiff),
            _ => None,
        };
        preferred.or_else(|| {
            Mime::ALL
                .iter()
                .copied()
                .find(|m| !m.extension().is_empty() && m.extension() == ext)
        })
    }

    pub fn is_image(self) -> bool {
        self.group() == MimeGroup::Image
    }

    pub fn is_animation(self) -> bool {
        self.group() == MimeGroup::Animation
    }

    pub fn is_video(self) -> bool {
        self.group() == MimeGroup::Video
    }

    pub fn is_audio(self) -> bool {
        self.group() == MimeGroup::Audio
    }

    /// Still images and animations: anything a plain image decoder can open.
    pub fn is_image_like(self) -> bool {
        matches!(self.group(), MimeGroup::Image | MimeGroup::Animation)
    }

    /// Whether Hydrus would render a thumbnail for this type.
    pub fn has_thumbnail(self) -> bool {
        match self.group() {
            MimeGroup::Image | MimeGroup::Animation | MimeGroup::Video | MimeGroup::Audio => true,
            _ => matches!(
                self,
                Mime::ImageSvg
                    | Mime::ApplicationPdf
                    | Mime::ApplicationFlash
                    | Mime::ApplicationClip
                    | Mime::ApplicationProcreate
                    | Mime::ApplicationCbz
                    | Mime::ApplicationPptx
                    | Mime::ApplicationPaintDotNet
                    | Mime::ApplicationEpub
                    | Mime::ApplicationPsd
                    | Mime::ApplicationKrita
                    | Mime::ImageOpenraster
            ),
        }
    }

    /// Human-friendly short name, used by the CLI and the API.
    pub fn display_name(self) -> String {
        let ext = self.extension();
        if ext.is_empty() {
            self.mime_type().to_string()
        } else if self.is_animation() {
            format!("animated {ext}")
        } else {
            ext.to_string()
        }
    }
}

impl fmt::Display for Mime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display_name())
    }
}

impl Serialize for Mime {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u16(self.hydrus_id())
    }
}

impl<'de> Deserialize<'de> for Mime {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let id = u16::deserialize(deserializer)?;
        Ok(Mime::from_hydrus_id(id).unwrap_or(Mime::ApplicationUnknown))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip() {
        for m in Mime::ALL {
            assert_eq!(Mime::from_hydrus_id(m.hydrus_id()), Some(*m));
        }
        assert_eq!(Mime::from_hydrus_id(95), None);
    }

    #[test]
    fn hydrus_values_pinned() {
        assert_eq!(Mime::ImageJpeg.hydrus_id(), 1);
        assert_eq!(Mime::ImageWebp.hydrus_id(), 33);
        assert_eq!(Mime::AnimationWebp.hydrus_id(), 83);
        assert_eq!(Mime::ImageGif.hydrus_id(), 68);
        assert_eq!(Mime::ApplicationUnknown.hydrus_id(), 101);
    }

    #[test]
    fn lookups_prefer_static_variants() {
        assert_eq!(Mime::from_mime_type("image/gif"), Some(Mime::ImageGif));
        assert_eq!(Mime::from_mime_type("image/jpeg"), Some(Mime::ImageJpeg));
        assert_eq!(Mime::from_extension(".JPG"), Some(Mime::ImageJpeg));
        assert_eq!(Mime::from_extension("kra"), Some(Mime::ApplicationKrita));
    }
}
