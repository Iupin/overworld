// About view: app and ffmpeg versions, Overworld's licence, third-party notices, ffmpeg
// licence and source, privacy note. Also shown
// as the last section of Settings (`embedded`: no page title of its own).

import { useEffect, useState } from "react";
import { open as openExternal } from "@tauri-apps/plugin-shell";
import { getAbout } from "../api";
import { AppMark } from "../components/Icons";
import WhatsNew from "../components/WhatsNew";
import { errorMessage } from "../lib/errors";
import { whatsNewCurrent, type ReleaseNotes } from "../lib/updates";
import type { About as AboutInfo } from "../types";

export default function About({ embedded = false }: { embedded?: boolean }) {
  const [info, setInfo] = useState<AboutInfo | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notes, setNotes] = useState<ReleaseNotes | null>(null);
  const [notesState, setNotesState] = useState<"idle" | "loading" | string>("idle");
  const [showNotices, setShowNotices] = useState(false);

  const showWhatsNew = () => {
    setNotesState("loading");
    whatsNewCurrent().then(
      (n) => {
        setNotesState("idle");
        setNotes(n);
      },
      // The backend's error says the same, behind its "network error:" label.
      () => setNotesState("The release notes could not be loaded. Check your internet connection and try again."),
    );
  };

  useEffect(() => {
    let cancelled = false;
    getAbout()
      .then((a) => !cancelled && setInfo(a))
      .catch((e) => !cancelled && setError(errorMessage(e)));
    return () => {
      cancelled = true;
    };
  }, []);

  return (
    <div className="ow-page">
      {!embedded && <h1 className="ow-view-title">About</h1>}
      {error && (
        <p className="ow-error" role="alert">
          {error}
        </p>
      )}
      {info && (
        <>
          <div className="ow-about-hero">
            <AppMark size={48} />
            <div>
              <p className="ow-about-name">Overworld</p>
              <p className="ow-muted" style={{ margin: 0 }}>
                Game clips, saved with one key.
              </p>
            </div>
          </div>
          <section className="ow-section" aria-label="Versions">
          <dl className="ow-facts">
            <dt>Overworld</dt>
            <dd>{info.appVersion}</dd>
            <dt>ffmpeg</dt>
            <dd>{info.ffmpegVersion}</dd>
            <dt>ffmpeg source</dt>
            <dd>
              <a
                href={info.ffmpegSourceUrl}
                target="_blank"
                rel="noreferrer"
                onClick={(e) => {
                  // The webview does not open new windows; hand the link to the browser.
                  e.preventDefault();
                  void openExternal(info.ffmpegSourceUrl);
                }}
              >
                {info.ffmpegSourceUrl}
              </a>
            </dd>
          </dl>
          <div className="ow-about-whats-new">
            <button
              type="button"
              className="ow-button"
              onClick={showWhatsNew}
              disabled={notesState === "loading"}
            >
              {notesState === "loading" ? "Loading release notes…" : "What's new in this version"}
            </button>
            {notesState !== "idle" && notesState !== "loading" && (
              <p className="ow-error" role="alert">
                {notesState}
              </p>
            )}
          </div>
          </section>
          <section className="ow-section" aria-labelledby="about-app-license">
            <h2 className="ow-section-title" id="about-app-license">
              Overworld licence
            </h2>
            <p className="ow-muted">
              Overworld's own code is released under the MIT licence. The bundled ffmpeg is a separate program under
              its own licence, below.
            </p>
            <pre className="ow-license">{info.appLicense}</pre>
          </section>
          <section className="ow-section" aria-labelledby="about-notices">
            <h2 className="ow-section-title" id="about-notices">
              Third-party notices
            </h2>
            <p className="ow-muted">
              The licences of the open-source Rust crates and npm packages compiled into Overworld. The installer
              also puts them in THIRD-PARTY-NOTICES.txt in its resources folder.
            </p>
            <button
              type="button"
              className="ow-button"
              aria-expanded={showNotices}
              aria-controls="about-notices-text"
              onClick={() => setShowNotices((s) => !s)}
            >
              {showNotices ? "Hide notices" : "Show notices"}
            </button>
            {/* Rendered only when asked for: the text is several hundred kilobytes. */}
            {showNotices && (
              <pre className="ow-license" id="about-notices-text">
                {info.thirdPartyNotices}
              </pre>
            )}
          </section>
          <section className="ow-section" aria-labelledby="about-license">
            <h2 className="ow-section-title" id="about-license">
              ffmpeg licence
            </h2>
            <pre className="ow-license">{info.ffmpegLicense}</pre>
          </section>
        </>
      )}
      {notes && <WhatsNew notes={notes} onClose={() => setNotes(null)} />}
      <section className="ow-section" aria-labelledby="about-privacy">
        <h2 className="ow-section-title" id="about-privacy">
          Privacy
        </h2>
        <p>
          The only network traffic is artwork lookups (game name or store id), update checks and
          release notes. Update checks are plain downloads of the latest release's update file from
          GitHub (every 6 hours while the app runs, and when you press the update button): they send
          no account, settings or system details. No accounts, no telemetry.
        </p>
      </section>
    </div>
  );
}
