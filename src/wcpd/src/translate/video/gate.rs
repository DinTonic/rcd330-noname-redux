//! The one place that decides whether video may play.
//!
//! There is no way yet to tell whether the car is moving, so an output that shows a picture is always refused. It may
//! only be let through by a lock that refuses video while the car moves AND when its speed is unknown.

/// Asked for every video, and every second while one plays. `shows`: the output puts a picture on the screen.
pub fn video_allowed(shows: bool) -> Result<(), &'static str> {
    if shows {
        return Err("the car's speed is unknown");
    }
    Ok(())
}
