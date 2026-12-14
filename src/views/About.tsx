// About view: the app's version, FFmpeg (which one, where from, its licence; it is not part
// of Overworld), Overworld's licence, third-party notices, privacy note. Also shown as the
// last section of Settings (`embedded`: no page title of its own).

import { useEffect, useState } from "react";
import { open as openExternal } from "@tauri-apps/plugin-shell";
import { getAbout } from "../api";
import { useFfmpeg } from "../components/Ffmpeg";
import { AppMark } from "../components/Icons";
import WhatsNew from "../components/WhatsNew";
import { errorMessage } from "../lib/errors";
import { kindLabel, type FfmpegStatus } from "../lib/ffmpeg";
import { whatsNewCurrent, type ReleaseNotes } from "../lib/updates";
import type { About as AboutInfo } from "../types";

function Link({ href, children }: { href: string; children?: React.ReactNode }) {
  return (
    <a
      href={href}
      target="_blank"
      rel="noreferrer"
      onClick={(e) => {
        // The webview does not open new windows; hand the link to the browser.
        e.preventDefault();
        void openExternal(href);
      }}
    >
      {children ?? href}
    </a>
  );
}

/** Which FFmpeg is in use, where it came from, and its licence. */
function FfmpegFacts({ status }: { status: FfmpegStatus | null }) {
  const current = status?.current ?? null;
  return (
    <section className="ow-section" aria-labelledby="about-ffmpeg">
      <h2 className="ow-section-title" id="about-ffmpeg">
        FFmpeg
      </h2>
      <p className="ow-muted">
        Overworld records and edits with FFmpeg, a separate open-source program. FFmpeg is licensed under the GNU
        Lesser General Public License (LGPL) version 3 by its authors and is not part of Overworld. Overworld
        downloads it on first start, or uses an ffmpeg.exe you choose.
      </p>
      <dl className="ow-facts ow-ffmpeg-facts">
        <dt>Version</dt>
        <dd>{current ? current.version : status?.job.state === "checking" || !status ? "Looking for FFmpeg…" : "Not installed"}</dd>
        {current && (
          <>
            <dt>Source</dt>
            <dd>{kindLabel(current.kind)}{current.kind === "managed" && !current.tested ? " (untested newer build)" : ""}</dd>
            <dt>Location</dt>
            <dd className="ow-path">{current.path}</dd>
            {current.sourceUrl && (
              <>
                <dt>Downloaded from</dt>
                <dd>
                  <Link href={current.sourceUrl} />
                </dd>
              </>
            )}
          </>
        )}
        <dt>FFmpeg project</dt>
        <dd>
          <Link href={status?.facts.siteUrl ?? "https://ffmpeg.org/"} />
        </dd>
        <dt>Build publisher</dt>
        <dd>
          <Link href={status?.facts.publisherUrl ?? "https://github.com/FFmpeg-Builds/FFmpeg-Builds"} />
        </dd>
      </dl>
    </section>
  );
}

export default function About({ embedded = false }: { embedded?: boolean }) {
  const ffmpeg = useFfmpeg();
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
          <FfmpegFacts status={ffmpeg.status} />
          <section className="ow-section" aria-labelledby="about-app-license">
            <h2 className="ow-section-title" id="about-app-license">
              Overworld licence
            </h2>
            <p className="ow-muted">
              Overworld's own code is released under the MIT licence. FFmpeg is not part of Overworld and has its own
              licence (see FFmpeg above).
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
        </>
      )}
      {notes && <WhatsNew notes={notes} onClose={() => setNotes(null)} />}
      <section className="ow-section" aria-labelledby="about-privacy">
        <h2 className="ow-section-title" id="about-privacy">
          Privacy
        </h2>
        <p>
          Overworld contacts the internet only for: artwork lookups (game name or store id); update
          checks and release notes from GitHub (shortly after start, every 6 hours while the app runs,
          when the window is shown after a long time, and when you press the update button); and the
          one-time FFmpeg download from GitHub (it starts by itself in first-run setup, and once in a
          dialog when an existing installation has no FFmpeg; otherwise only when you press
          Download or Retry). These
          are plain downloads that send no account, settings or system details. No accounts, no
          telemetry.
        </p>
      </section>
    </div>
  );
}
