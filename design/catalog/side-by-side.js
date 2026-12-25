// The states of samples.json as each app draws them, next to the catalog's
// sections. The pictures come from the apps' own tests (make samples).
// ?theme=dark and ?section=<id> narrow it down. A new platform is a new entry.
const apps = [['mac', 'Mac'], ['android', 'Android']];

const params = new URLSearchParams(location.search);
const theme = params.get('theme') === 'dark' ? 'dark' : 'light';
const only = params.get('section');
document.documentElement.dataset.theme = theme;
for (const button of document.querySelectorAll('#appearance button')) {
  button.setAttribute('aria-pressed', String(button.dataset.v === theme));
  button.addEventListener('click', () => {
    params.set('theme', button.dataset.v);
    location.search = params;
  });
}

const samples = await (await fetch('../samples.json')).json();
const loaded = Date.now(); // never a cached picture
const picture = (app, name, id, title) =>
  `<img src="../.samples/${app}/${id}-${theme}.png?${loaded}" alt="${title} on ${name}" onerror="this.replaceWith('No picture for ${name}: run make samples')">`;
document.getElementById('sections').innerHTML = Object.entries(samples).filter(([id]) => !only || id === only).map(([id, section]) => `
  <section class="block" id="${id}"><h2>${section.title}</h2><p class="lead">Spec: design/components/${section.spec}</p>
    <div class="pair">
      <div class="states">
        ${apps.map(([, name]) => `<span class="label">${name}</span>`).join('')}
        ${Object.entries(section.states).map(([state, title]) => `<h3>${title}</h3>${apps.map(([app, name]) => `<div>${picture(app, name, `${id}-${state}`, title)}</div>`).join('')}`).join('')}
      </div>
      <div class="catalog" style="--frames: ${section.catalog.length}"><span class="label">Catalog</span>
        ${section.catalog.map((part) => `<iframe title="Catalog: ${part}" loading="lazy" src="index.html?section=${part}&theme=${theme}"></iframe>`).join('')}
      </div>
    </div>
  </section>`).join('');
