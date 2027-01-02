export const style = `
:root {
  color-scheme: light dark;
  --line: color-mix(in srgb, currentColor 18%, transparent);
  --quiet: color-mix(in srgb, currentColor 65%, transparent);
  --accent: light-dark(#0a58ca, #7db2ff);
  font: 17px/1.5 system-ui, sans-serif;
}
body { max-width: 42rem; margin: 0 auto; padding: 0 1.25rem 4rem; }
header { display: flex; align-items: center; gap: 1rem; padding: 1.25rem 0; }
header > a { margin-right: auto; color: inherit; font-weight: 700; text-decoration: none; }
h1 { margin: 2rem 0 1rem; font-size: 1.9rem; line-height: 1.2; overflow-wrap: anywhere; }
h2 { margin: 2.5rem 0 0.5rem; font-size: 1.15rem; }
p { margin: 0.5rem 0 1rem; }
a { color: var(--accent); }
ul { margin: 0 0 1rem; padding: 0; list-style: none; }
li {
  display: flex; flex-wrap: wrap; align-items: baseline; gap: 0.25rem 1rem;
  padding: 0.7rem 0; border-top: 1px solid var(--line);
}
li:last-child { border-bottom: 1px solid var(--line); }
li > :first-child { margin-right: auto; overflow-wrap: anywhere; }
small { color: var(--quiet); font-size: 0.9rem; }
form { display: inline-flex; flex-wrap: wrap; gap: 0.6rem; margin: 0; }
input, button, .button {
  padding: 0.5rem 0.9rem; border: 1px solid var(--line); border-radius: 0.5rem;
  background: none; color: inherit; font: inherit; text-decoration: none;
}
button, .button { cursor: pointer; }
button:hover, .button:hover { border-color: currentColor; }
.main { border-color: transparent; background: #0a58ca; color: #fff; font-weight: 600; }
li button, header button { padding: 0.15rem 0.6rem; font-size: 0.9rem; }
summary { color: var(--quiet); font-size: 0.9rem; cursor: pointer; }
main > details { margin-top: 3rem; }
details[open] { flex-basis: 100%; }
details[open] form { margin-top: 0.5rem; }
code {
  display: block; margin: 1rem 0; padding: 0.8rem 1rem; border-radius: 0.5rem;
  background: color-mix(in srgb, currentColor 8%, transparent);
  overflow-wrap: anywhere; user-select: all;
}
:focus-visible { outline: 3px solid var(--accent); outline-offset: 2px; }
`;
