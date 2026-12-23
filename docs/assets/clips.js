// Feature recordings: each bullet button loads assets/video/<data-clip>.mp4 into
// its section's player and plays it. A missing file shows a placeholder instead.
for (const player of document.querySelectorAll(".player")) {
  const video = player.querySelector("video");
  const placeholder = player.querySelector(".shot-placeholder");
  const buttons = [...(player.closest(".feature") ?? player).querySelectorAll("button[data-clip]")];

  const show = (name, play) => {
    for (const b of buttons) b.setAttribute("aria-pressed", b.dataset.clip === name);
    video.hidden = false;
    placeholder.hidden = true;
    placeholder.textContent = `Recording not added yet: assets/video/${name}.mp4`;
    // #t=0.1 makes browsers paint the first frame as a still before playback.
    video.src = `assets/video/${name}.mp4#t=0.1`;
    if (play) video.play().catch(() => {});
  };

  video.addEventListener("error", () => {
    video.hidden = true;
    placeholder.hidden = false;
  });
  for (const b of buttons) b.addEventListener("click", () => show(b.dataset.clip, true));

  const first = player.dataset.clip ?? buttons[0]?.dataset.clip;
  if (first) show(first, false);
}
