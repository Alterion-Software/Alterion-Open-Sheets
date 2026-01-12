//! Starting the account work that needs a network, and taking the answer back.
//!
//! Signing in waits for a person in a browser, and reading the account again
//! waits for a server. Neither may happen where the interface runs, so each of
//! these does the same three things:
//!
//! ```text
//!   1  gather what the work needs, and say what is being waited for
//!   2  hand it to a thread
//!   3  take the answer back where the state can be written
//! ```
//!
//! The session goes with the work rather than being borrowed by it. There is
//! only ever one, in one place: the server spends a refresh token the moment
//! it is used and treats a second use of a spent one as a stolen token, so two
//! copies renewing at once would revoke the account they share.

use gpui::{App, Entity};

use crate::cloud;
use crate::state::{AppState, Edit, Working};

pub fn sign_in(state: &Entity<AppState>, cx: &mut App) {
    let Some((issuer, client_id)) = state.edit(cx, |s| s.start_sign_in()) else {
        return;
    };
    let state = state.clone();
    cloud::off_thread(
        cx,
        move || cloud::sign_in(&issuer, &client_id),
        move |outcome, cx| match outcome {
            Some(outcome) => state.edit(cx, |s| s.sign_in_landed(outcome)),
            None => state.edit(cx, |s| s.worker_lost("Signing in")),
        },
    );
}

pub fn sign_out(state: &Entity<AppState>, cx: &mut App) {
    let Some(session) = state.edit(cx, |s| s.hand_over(Working::SigningOut)) else {
        return;
    };
    let state = state.clone();
    cloud::off_thread(
        cx,
        move || cloud::sign_out(&session).map_err(|error| error.to_string()),
        move |outcome, cx| match outcome {
            Some(outcome) => state.edit(cx, |s| s.sign_out_landed(outcome)),
            // The session went with the worker, so signing out is what this
            // amounts to anyway. Saying so beats leaving a button spinning.
            None => state.edit(cx, |s| {
                s.sign_out_landed(Err("Signing out stopped unexpectedly. This machine is signed out; \
                     sign out from your account page as well if it is shared."
                    .into()))
            }),
        },
    );
}

pub fn refresh_account(state: &Entity<AppState>, cx: &mut App) {
    let Some(mut session) = state.edit(cx, |s| s.hand_over(Working::ReadingAccount)) else {
        return;
    };
    let state = state.clone();
    cloud::off_thread(
        cx,
        move || {
            let outcome = session.refresh_account().map_err(|error| error.to_string());
            (session, outcome)
        },
        move |done, cx| match done {
            // `hand_back` puts the account on the card, so a refreshed name
            // lands with the session. A failure to read it again is said where
            // the account is shown, and the session is kept: the details on
            // screen are still the last ones that were true.
            Some((session, outcome)) => state.edit(cx, |s| {
                s.hand_back(session);
                if let Err(why) = outcome {
                    s.cloud_message = Some(why);
                }
            }),
            None => state.edit(cx, |s| s.worker_lost("Reading your account details")),
        },
    );
}
