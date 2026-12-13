// The themed backdrop behind the whole window: the default gradient, two blurred artwork
// layers that cross-fade on a theme change (see theme.ts), and the scrim that keeps text
// legible. Pure markup; styles/shell.css does the rest.

export default function Backdrop() {
  return (
    <div className="ow-backdrop" aria-hidden="true">
      <div className="ow-backdrop-art" data-layer="a" />
      <div className="ow-backdrop-art" data-layer="b" />
      <div className="ow-backdrop-scrim" />
    </div>
  );
}
