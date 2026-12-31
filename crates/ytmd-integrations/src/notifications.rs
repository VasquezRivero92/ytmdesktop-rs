use notify_rust::Notification;
use tracing::warn;

pub fn show_song_notification(title: &str, artist: &str) {
    let summary = title.to_string();
    let body = artist.to_string();
    std::thread::spawn(move || {
        if let Err(e) = Notification::new()
            .appname("YouTube Music Desktop")
            .summary(&summary)
            .body(&body)
            .show()
        {
            warn!("Failed to show OS notification: {e}");
        }
    });
}
