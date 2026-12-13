// About view: app and ffmpeg versions, ffmpeg licence and source, privacy note.

import { useEffect, useState } from "react";
import { open as openExternal } from "@tauri-apps/plugin-shell";
import { getAbout } from "../api";
import { errorMessage } from "../lib/errors";
import type { About as AboutInfo } from "../types";

export default function About() {
  const [info, setInfo] = useState<AboutInfo | null>(null);
  const [error, setError] = useState<string | null>(null);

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
      <h1 className="ow-view-title">About</h1>
      {error && (
        <p className="ow-error" role="alert">
          {error}
        </p>
      )}
      {info && (
        <>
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
          <section className="ow-section" aria-labelledby="about-license">
            <h2 className="ow-section-title" id="about-license">
              ffmpeg licence
            </h2>
            <pre className="ow-license">{info.ffmpegLicense}</pre>
          </section>
        </>
      )}
      <section className="ow-section" aria-labelledby="about-privacy">
        <h2 className="ow-section-title" id="about-privacy">
          Privacy
        </h2>
        <p>
          The only network traffic is artwork lookups (game name or store id) and update checks.
          No accounts, no telemetry.
        </p>
      </section>
    </div>
  );
}
