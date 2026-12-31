use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InnerTubeClientKind {
    WebRemix,
    Web,
    VisionOs,
    AndroidVr,
    Android,
    Ios,
}

impl InnerTubeClientKind {
    pub fn context(&self) -> Value {
        match self {
            Self::WebRemix => json!({
                "client": {
                    "clientName": "WEB_REMIX",
                    "clientVersion": "1.20250219.01.00",
                    "hl": "es",
                    "gl": "US"
                }
            }),
            Self::Web => json!({
                "client": {
                    "clientName": "WEB",
                    "clientVersion": "2.20250219.01.00",
                    "hl": "es",
                    "gl": "US"
                }
            }),
            Self::VisionOs => json!({
                "client": {
                    "clientName": "VISIONOS",
                    "clientVersion": "0.1",
                    "osName": "visionOS",
                    "osVersion": "1.3.21O771",
                    "hl": "en",
                    "gl": "US"
                }
            }),
            Self::AndroidVr => json!({
                "client": {
                    "clientName": "ANDROID_VR",
                    "clientVersion": "1.65.10",
                    "deviceMake": "Oculus",
                    "deviceModel": "Quest 3",
                    "androidSdkVersion": 32,
                    "osName": "Android",
                    "osVersion": "12L",
                    "hl": "en",
                    "gl": "US"
                }
            }),
            Self::Android => json!({
                "client": {
                    "clientName": "ANDROID",
                    "clientVersion": "20.10.38",
                    "androidSdkVersion": 30,
                    "osName": "Android",
                    "osVersion": "11",
                    "hl": "en",
                    "gl": "US"
                }
            }),
            Self::Ios => json!({
                "client": {
                    "clientName": "IOS",
                    "clientVersion": "20.10.4",
                    "deviceMake": "Apple",
                    "deviceModel": "iPhone16,2",
                    "osName": "iPhone",
                    "osVersion": "18.3.2.22D82",
                    "hl": "en",
                    "gl": "US"
                }
            }),
        }
    }

    pub fn user_agent(&self) -> &'static str {
        match self {
            Self::WebRemix | Self::Web => "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/133.0.0.0 Safari/537.36",
            Self::VisionOs => "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15",
            Self::AndroidVr => "com.google.android.apps.youtube.vr.oculus/1.65.10 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip",
            Self::Android => "com.google.android.youtube/20.10.38 (Linux; U; Android 11) gzip",
            Self::Ios => "com.google.ios.youtube/20.10.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)",
        }
    }

    pub fn client_name_header(&self) -> &'static str {
        match self {
            Self::WebRemix => "67",
            Self::Web => "1",
            Self::VisionOs => "101",
            Self::AndroidVr => "28",
            Self::Android => "3",
            Self::Ios => "5",
        }
    }

    pub fn client_version_header(&self) -> &'static str {
        match self {
            Self::WebRemix => "1.20250219.01.00",
            Self::Web => "2.20250219.01.00",
            Self::VisionOs => "0.1",
            Self::AndroidVr => "1.65.10",
            Self::Android => "20.10.38",
            Self::Ios => "20.10.4",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioStreamInfo {
    pub url: String,
    pub mime_type: String,
    pub user_agent: String,
    pub bitrate: u64,
    pub content_length: Option<u64>,
    pub duration_seconds: u64,
    pub title: String,
    pub author: String,
    pub channel_id: String,
    pub thumbnails: Vec<ytmd_core::Thumbnail>,
}
