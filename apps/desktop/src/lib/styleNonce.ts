/**
 * The nonce the hosted server gives the page for inline `<style>` elements
 * (#1341). Its CSP has no `style-src 'unsafe-inline'`, so the one inline
 * style the app makes, the `<style>` WaveSurfer writes into each waveform's
 * shadow root, needs the nonce of this page load. `edytlab-server` puts it in
 * `<meta name="csp-nonce">` when it sends `index.html`; the desktop build and
 * `vite` have no such tag and keep `'unsafe-inline'`, so this is `undefined`
 * there and WaveSurfer writes its style without one.
 */
export function styleNonce(): string | undefined {
  const tag = document.querySelector<HTMLMetaElement>('meta[name="csp-nonce"]');
  return tag?.content || undefined;
}
