// Points every download button at the installer of the newest published release.
// Without this script, or if GitHub doesn't answer, the buttons open the releases page.
import { repo } from '../links.js';

(async () => {
  const buttons = document.querySelectorAll('.download'), version = document.querySelector('.version');
  let answer;
  try {
    answer = await fetch('https://api.github.com/repos/irving-caamal/patchbay/releases/latest');
  } catch { return; }
  if (answer.status === 404) { // nothing published yet
    for (const b of buttons) {
      b.href = `${repo}#install`;
      b.textContent = 'Build it from source';
    }
    version.textContent = 'The first download is on its way. For macOS 14.2 or later.';
    return;
  }
  if (!answer.ok) return;
  const release = await answer.json();
  const file = release.assets.find(a => a.name.endsWith('.pkg'));
  if (!file) return;
  for (const b of buttons) b.href = file.browser_download_url;
  version.textContent = `Version ${release.tag_name.replace(/^v/, '')}, ${(file.size / 1e6).toFixed(1)} MB. ${version.textContent}`;
})();
