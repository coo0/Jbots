// The local desktop shell installs immutable artwork before mounting the UI.
// A remote workspace or a translated display name must not select the brand.
export interface DesktopArtwork {
  readonly mark: string;
  readonly icon: string;
}

let artwork: DesktopArtwork | undefined;

export function setDesktopArtwork(value: DesktopArtwork | undefined): void {
  artwork = value;
}

export function desktopArtwork(): DesktopArtwork | undefined {
  return artwork;
}
