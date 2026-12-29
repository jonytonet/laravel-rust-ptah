//! A stack Vue do `ptah:install --stack vue` (F5-B): as mesmas telas da stack React, com os
//! componentes de `@ptah-ui/kit/vue`, num app Laravel for Rust com Inertia + Vue.
//!
//! O esqueleto do `laravel new` vem com React. Nao ha starter Vue no Laravel for Rust 0.1.4 (as
//! docs dizem que o Inertia aceita React, Vue e Svelte, mas o app novo vem so com React), entao o
//! install troca a entrada do frontend quando ela ainda e a do esqueleto:
//!
//! - `resources/js/app.ts` (o `createInertiaApp` do `@inertiajs/vue3`);
//! - `resources/views/app.html`: `vite("resources/js/app.ts", ".../pages/" ~ page.component ~ ".vue")`
//!   sem o `vite_react_refresh()`;
//! - `vite.config.ts`: `@vitejs/plugin-vue` no lugar do `@vitejs/plugin-react`, `dedupe: ['vue']`;
//! - `npm install vue @inertiajs/vue3 @vitejs/plugin-vue`.
//!
//! As paginas `.tsx` do esqueleto ficam (nao sao apagadas): o plugin do Inertia passa a procurar
//! `.vue`. O README do crate descreve o mesmo caminho para quem prefere fazer a mao.

use std::fs;
use std::path::Path;
use std::process::Command;

use laravel::console::Console;

use crate::forge::write;
use crate::install::{place, report};

/// O app usa Vue: o `@inertiajs/vue3` no package.json, ou a pagina `Crud.vue` ja existe.
pub(crate) fn is_vue(root: &Path) -> bool {
    fs::read_to_string(root.join("package.json")).unwrap_or_default().contains("\"@inertiajs/vue3\"") || root.join("resources").join("js").join("pages").join("Ptah").join("Crud.vue").exists()
}

/// O layout do ptah para o Inertia + Vue: o `PtahLayout` do @ptah-ui/kit/vue, persistente.
pub(crate) const SHELL_VUE: &str = r#"<!--
  O layout do ptah (laravel-rust-ptah, stack Vue): sidebar com o menu, barra do topo (conta, sair,
  perfil, claro/escuro), o menu pessoal e o assistente de IA. Gerado por `ptah:install --stack vue`;
  pode editar.

  E um "persistent layout" do Inertia: fica montado entre as paginas, e um clique no menu troca so
  o conteudo (router.visit). Uma pagina sua usa o mesmo layout assim:

      <script setup lang="ts">
      import PtahShell from '../ptah/PtahShell.vue';
      defineOptions({ layout: PtahShell });
      </script>

  e, no handler, a prop `ptah` desenha o menu ja no primeiro quadro (opcional):
      inertia::render("Relatorios", props! { ptah => ptah::layout_props(&request).await? })
-->
<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue';
import { router, usePage } from '@inertiajs/vue3';
import { PtahApi, PtahLayout, setNavigationHandler, setSnapshotScope } from '@ptah-ui/kit/vue';
import type { PtahBoot } from '@ptah-ui/kit/vue';
import '@ptah-ui/kit/ui.css';

/** A prop `ptah` das paginas (laravel-rust-ptah: shell::layout_props). */
interface PtahShellInfo {
    boot?: PtahBoot | null;
    api?: string;
    brand?: string;
    locale?: string;
    home?: string;
    profile?: string | null;
    logout?: boolean;
    theme_mode?: string | null;
}

const page = usePage<{ ptah?: PtahShellInfo }>();
// O layout fica montado: vale o que a primeira pagina trouxe (o boot so vem nela).
const info: PtahShellInfo = page.props.ptah ?? {};
const busy = ref(false);
const api = new PtahApi({ baseUrl: info.api ?? '/ptah/api' });

// As listagens guardadas (instant) sao deste usuario.
setSnapshotScope(info.boot?.me?.user?.id, info.boot?.me?.company_id);

/** Vai para `url` pelo Inertia; uma resposta que nao e do Inertia vira um carregamento comum. */
function visitPtah(url: string): void {
    router.visit(url, {
        onHttpException: () => {
            window.location.assign(url);

            return false;
        },
    });
}

/** Os links da barra do topo (conta, administracao) e da trilha tambem trocam so o conteudo. */
function followChromeLink(event: MouseEvent): void {
    if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) {
        return;
    }
    const anchor = (event.target as Element).closest?.('.pl-dropdown a[href], .pl-crumbs a[href]');
    if (!(anchor instanceof HTMLAnchorElement) || (anchor.target && anchor.target !== '_self') || anchor.hasAttribute('download')) {
        return;
    }
    const url = new URL(anchor.href, window.location.href);
    if (url.origin !== window.location.origin || anchor.getAttribute('href')?.startsWith('#')) {
        return;
    }
    event.preventDefault();
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
    visitPtah(url.href);
}

let stops: Array<() => void> = [];
onMounted(() => {
    stops = [setNavigationHandler(visitPtah), router.on('start', () => (busy.value = true)), router.on('finish', () => (busy.value = false))];
});
onBeforeUnmount(() => stops.forEach((stop) => stop()));

async function logout(): Promise<void> {
    const answer = await api.logout().catch(() => null);
    // Documento novo: a sessao e o token de CSRF mudaram.
    window.location.assign(answer?.redirect ?? '/login');
}

const path = computed(() => new URL(page.url, window.location.origin).pathname);
</script>

<template>
    <div style="display: contents" @click="followChromeLink">
        <PtahLayout
            :api="api"
            :brand="info.brand"
            :locale="info.locale"
            :path="path"
            :on-navigate="visitPtah"
            :profile-url="info.profile ?? undefined"
            :on-logout="info.logout ? logout : undefined"
            :theme-mode-url="info.theme_mode ?? undefined"
            :boot="info.boot ?? null"
            :busy="busy"
        >
            <slot />
        </PtahLayout>
    </div>
</template>
"#;

/// A pagina de toda tela (o `Crud.tsx` da stack React).
pub(crate) const CRUD_VUE: &str = r#"<!--
  A pagina de toda tela do ptah (laravel-rust-ptah, stack Vue): a listagem, o formulario, o kanban, o
  calendario e o editor da config vem da API do ptah, pela chave da tela. Gerado por `ptah:forge`
  / `ptah:install --stack vue`; pode editar. locale: o idioma do servidor (PTAH_LOCALE).
-->
<script setup lang="ts">
import { computed } from 'vue';
import { PtahCrud, PtahPageHead, words } from '@ptah-ui/kit/vue';
import PtahShell from '../../ptah/PtahShell.vue';

defineOptions({ layout: PtahShell });
const props = defineProps<{ screen: string; title: string; locale?: string }>();
// O cabecalho da pagina do PHP (view.index.stub): o titulo e Dashboard / titulo.
const crumbs = computed(() => [{ label: words(props.locale).dashboard, url: '/dashboard' }, { label: props.title }]);
</script>

<template>
    <PtahPageHead v-if="title" :title="title" :crumbs="crumbs" />
    <!-- instant: a ultima listagem que esta aba viu aparece na hora e depois e atualizada. -->
    <PtahCrud :key="screen" :screen="screen" :locale="locale" instant />
</template>
"#;

/// The page of a panel (the `Panel.tsx` of the React stack).
pub(crate) const PANEL_VUE: &str = r#"<!--
  The page of a panel: a screen of cards that a plugin fills, such as the health of the application.
  Written by `ptah:install --stack vue`; yours to edit.
-->
<script setup lang="ts">
import { computed } from 'vue';
import { PtahPageHead, PtahPanel, words } from '@ptah-ui/kit/vue';
import PtahShell from '../../ptah/PtahShell.vue';

defineOptions({ layout: PtahShell });
const props = defineProps<{ screen: string; title: string; locale?: string }>();
const crumbs = computed(() => [{ label: words(props.locale).dashboard, url: '/dashboard' }, { label: props.title }]);
</script>

<template>
    <PtahPageHead v-if="title" :title="title" :crumbs="crumbs" />
    <PtahPanel :key="screen" :screen="screen" :locale="locale" />
</template>
"#;

pub(crate) const EXPORTS_VUE: &str = r#"<!--
  O painel de exportacoes do ptah (laravel-rust-ptah, stack Vue). Gerado por `ptah:install --stack vue`.
-->
<script setup lang="ts">
import { PtahExportsPanel } from '@ptah-ui/kit/vue';
import PtahShell from '../../ptah/PtahShell.vue';

defineOptions({ layout: PtahShell });
defineProps<{ locale?: string }>();
</script>

<template>
    <PtahExportsPanel :locale="locale" />
</template>
"#;

pub(crate) const DASHBOARD_VUE: &str = r#"<!--
  O dashboard (laravel-rust-ptah, stack Vue): os widgets declarados no provider (ptah::Widget).
  Gerado por `ptah:install --stack vue`; pode editar.
-->
<script setup lang="ts">
import { PtahDashboard } from '@ptah-ui/kit/vue';
import PtahShell from '../../ptah/PtahShell.vue';

defineOptions({ layout: PtahShell });
const props = defineProps<{ title?: string; locale?: string }>();
if (typeof document !== 'undefined' && props.title) {
    document.title = props.title;
}
</script>

<template>
    <PtahDashboard :locale="locale" />
</template>
"#;

/// As telas de convidado (login, esqueci, 2FA): sem o layout, com a resposta que a pagina trouxe.
fn guest_page(component: &str, what: &str) -> String {
    format!(
        "<!--\n  {what} do ptah (laravel-rust-ptah, stack Vue). Gerado por `ptah:install --stack vue`; pode editar.\n  A tela e o {component} do @ptah-ui/kit; as regras sao do servidor (/ptah/api/auth).\n-->\n\
<script setup lang=\"ts\">\n\
import {{ {component}, preloadAnswers }} from '@ptah-ui/kit/vue';\n\
import '@ptah-ui/kit/ui.css';\n\
\n\
const props = defineProps<{{ answers?: unknown; locale?: string }}>();\n\
// A resposta do GET auth/config que a pagina trouxe (o aviso e o status valem uma vez).\n\
preloadAnswers(props.answers);\n\
</script>\n\
\n\
<template>\n    <{component} :locale=\"locale\" />\n</template>\n"
    )
}

pub(crate) const RESET_VUE: &str = r#"<!--
  Redefinir a senha (laravel-rust-ptah, stack Vue). Gerado por `ptah:install --stack vue`; pode editar.
-->
<script setup lang="ts">
import { PtahResetPassword, preloadAnswers } from '@ptah-ui/kit/vue';
import '@ptah-ui/kit/ui.css';

const props = defineProps<{ token: string; email?: string; answers?: unknown; locale?: string }>();
preloadAnswers(props.answers);
</script>

<template>
    <PtahResetPassword :token="token" :email="email ?? ''" :locale="locale" />
</template>
"#;

pub(crate) const PROFILE_VUE: &str = r#"<!--
  O perfil de quem esta logado (laravel-rust-ptah, stack Vue), dentro do layout do ptah.
  Gerado por `ptah:install --stack vue`; pode editar. Sair fica na barra do topo.
-->
<script setup lang="ts">
import { PtahApi, PtahPageHead, PtahProfile, words } from '@ptah-ui/kit/vue';
import PtahShell from '../../ptah/PtahShell.vue';

defineOptions({ layout: PtahShell });
const props = defineProps<{ locale?: string }>();
const api = new PtahApi();
const t = words(props.locale);
</script>

<template>
    <PtahPageHead :title="t.profileTitle" :subtitle="t.profileSubtitle" />
    <PtahProfile :api="api" :locale="locale" />
</template>
"#;

/// A pagina `/` do esqueleto (o Welcome.tsx do React), em Vue. O "Entrar" vem do catalogo do
/// @ptah-ui/kit no idioma do `<html lang>` (PTAH_LOCALE).
pub(crate) const WELCOME_VUE: &str = r#"<!--
  A pagina inicial (o Welcome do esqueleto, em Vue). Gerado por `ptah:install --stack vue`.
  O texto vem do catalogo do @ptah-ui/kit, no idioma do <html lang> (PTAH_LOCALE).
-->
<script setup lang="ts">
import '@ptah-ui/kit/ui.css';
import { words } from '@ptah-ui/kit/vue';

const t = words();
</script>

<template>
    <main style="min-height: 100vh; display: grid; place-items: center; font-family: system-ui, sans-serif">
        <div style="text-align: center">
            <h1 style="font-size: 2rem; font-weight: 600">Laravel for Rust + ptah (Vue)</h1>
            <p style="margin-top: 0.75rem"><a href="/login" style="text-decoration: underline">{{ t.signIn }}</a></p>
        </div>
    </main>
</template>
"#;

/// O `Welcome.vue` com o "Entrar" fixo (antes da auditoria de idioma): trocado se nao foi editado.
const WELCOME_VUE_V1: &str = r#"<!--
  A pagina inicial (o Welcome do esqueleto, em Vue). Gerado por `ptah:install --stack vue`.
-->
<script setup lang="ts">
import '@ptah-ui/kit/ui.css';
</script>

<template>
    <main style="min-height: 100vh; display: grid; place-items: center; font-family: system-ui, sans-serif">
        <div style="text-align: center">
            <h1 style="font-size: 2rem; font-weight: 600">Laravel for Rust + ptah (Vue)</h1>
            <p style="margin-top: 0.75rem"><a href="/login" style="text-decoration: underline">Entrar</a></p>
        </div>
    </main>
</template>
"#;

/// A pagina de erro do Inertia (o `Error.tsx` do esqueleto), em Vue.
pub(crate) const ERROR_VUE: &str = r#"<!--
  O erro do Inertia (o Error.tsx do esqueleto, em Vue). O ptah:install deixa os erros com as views
  de resources/views/errors; esta pagina so vale se o HandleInertiaRequests voltar a Some("Error").
-->
<script setup lang="ts">
defineProps<{ status?: number; message?: string }>();
</script>

<template>
    <main style="padding: 2rem; font-family: system-ui, sans-serif">
        <h1>{{ status }}</h1>
        <p>{{ message }}</p>
    </main>
</template>
"#;

/// Uma pagina de administracao: a tela do @ptah-ui/kit/vue dentro do layout.
pub(crate) fn admin_page(name: &str, component: &str) -> String {
    format!(
        "<!--\n  Uma tela de administracao do ptah (laravel-rust-ptah, stack Vue): {component} do @ptah-ui/kit, no layout\n  do ptah. Gerado por `ptah:install --stack vue`; pode editar. O servidor confere quem pode abrir.\n-->\n\
<script setup lang=\"ts\">\n\
import {{ {component} }} from '@ptah-ui/kit/vue';\n\
import PtahShell from '../../../ptah/PtahShell.vue';\n\
\n\
defineOptions({{ name: '{name}', layout: PtahShell }});\n\
const props = defineProps<{{ title?: string; locale?: string }}>();\n\
if (typeof document !== 'undefined' && props.title) {{\n    document.title = props.title;\n}}\n\
</script>\n\
\n\
<template>\n    <{component} :locale=\"locale\" />\n</template>\n"
    )
}

/// A entrada do frontend Vue.
pub(crate) const APP_TS: &str = r#"// A entrada do frontend (laravel-rust-ptah, stack Vue): o Inertia com Vue. As paginas sao os
// resources/js/pages/**/*.vue (o plugin @inertiajs/vite as acha pelo import do @inertiajs/vue3).
import '../css/app.css';
import { createInertiaApp, router } from '@inertiajs/vue3';
import { createApp, h } from 'vue';

void createInertiaApp({
    serverHead: true,
    progress: {
        color: '#F53003',
    },
    setup({ el, App, props, plugin }) {
        if (!el) {
            return;
        }
        createApp({ render: () => h(App, props) })
            .use(plugin)
            .mount(el);
    },
});

if (import.meta.env.DEV && typeof document !== 'undefined') {
    document.addEventListener('laravel:restarted', (event) => {
        event.preventDefault();
        router.reload();
    });
}
"#;

/// A entrada da 0.0.1 (o `mount(el)` sem a guarda: o `tsc` recusava `HTMLElement | null`).
pub(crate) const APP_TS_0_0_1: &str = r#"// A entrada do frontend (laravel-rust-ptah, stack Vue): o Inertia com Vue. As paginas sao os
// resources/js/pages/**/*.vue (o plugin @inertiajs/vite as acha pelo import do @inertiajs/vue3).
import '../css/app.css';
import { createInertiaApp, router } from '@inertiajs/vue3';
import { createApp, h } from 'vue';

void createInertiaApp({
    serverHead: true,
    progress: {
        color: '#F53003',
    },
    setup({ el, App, props, plugin }) {
        createApp({ render: () => h(App, props) })
            .use(plugin)
            .mount(el);
    },
});

if (import.meta.env.DEV && typeof document !== 'undefined') {
    document.addEventListener('laravel:restarted', (event) => {
        event.preventDefault();
        router.reload();
    });
}
"#;

pub(crate) const SHIMS: &str = "// Os componentes .vue para o TypeScript (laravel-rust-ptah, stack Vue).\ndeclare module '*.vue' {\n    import type { DefineComponent } from 'vue';\n    const component: DefineComponent<object, object, unknown>;\n    export default component;\n}\n";

/// As paginas da stack Vue: (caminho relativo a resources/js, conteudo).
pub(crate) fn pages(with_auth: bool) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![
        ("ptah/PtahShell.vue".into(), SHELL_VUE.into()),
        ("pages/Ptah/Crud.vue".into(), CRUD_VUE.into()),
        ("pages/Ptah/Exports.vue".into(), EXPORTS_VUE.into()),
        ("pages/Ptah/Panel.vue".into(), PANEL_VUE.into()),
        ("pages/Welcome.vue".into(), WELCOME_VUE.into()),
        ("pages/Error.vue".into(), ERROR_VUE.into()),
    ];
    if with_auth {
        out.push(("pages/Ptah/Login.vue".into(), guest_page("PtahLogin", "O login")));
        out.push(("pages/Ptah/ForgotPassword.vue".into(), guest_page("PtahForgotPassword", "O esqueci a senha")));
        out.push(("pages/Ptah/TwoFactor.vue".into(), guest_page("PtahTwoFactor", "O codigo do 2FA")));
        out.push(("pages/Ptah/ResetPassword.vue".into(), RESET_VUE.into()));
        out.push(("pages/Ptah/Profile.vue".into(), PROFILE_VUE.into()));
        out.push(("pages/Ptah/Dashboard.vue".into(), DASHBOARD_VUE.into()));
    }
    for (name, component, _) in crate::install::ADMIN_PAGES {
        out.push((format!("pages/Ptah/Admin/{name}.vue"), admin_page(name, component)));
    }
    out
}

/// Escreve as paginas (so as que faltam ou estao na versao gerada; editadas ficam).
pub(crate) fn place_pages(root: &Path, console: &mut Console, with_auth: bool) -> std::io::Result<()> {
    let js = root.join("resources").join("js");
    for (rel, content) in pages(with_auth) {
        let older: &[&str] = if rel == "pages/Welcome.vue" { &[WELCOME_VUE_V1] } else { &[] };
        report(console, &format!("resources/js/{rel}"), place(&js.join(&rel), &content, older)?);
    }
    report(console, "resources/js/vue-shims.d.ts", place(&js.join("vue-shims.d.ts"), SHIMS, &[])?);
    Ok(())
}

/// O `app.html` do esqueleto React passa a carregar a entrada Vue (Some(true): mudou).
pub(crate) fn root_view(html: &str) -> Option<String> {
    if html.contains("resources/js/app.ts\"") {
        return None;
    }
    let mut out = html.replace("resources/js/app.tsx\", \"resources/js/pages/\" ~ page.component ~ \".tsx\"", "resources/js/app.ts\", \"resources/js/pages/\" ~ page.component ~ \".vue\"");
    out = out.lines().filter(|l| !l.contains("vite_react_refresh()")).collect::<Vec<_>>().join("\n");
    if html.ends_with('\n') {
        out.push('\n');
    }
    (out != html && out.contains("resources/js/app.ts\"")).then_some(out)
}

/// O `vite.config.ts` do esqueleto com o plugin do Vue no lugar do React.
pub(crate) fn vite_config(code: &str) -> Option<String> {
    if code.contains("@vitejs/plugin-vue") {
        return None;
    }
    if !code.contains("@vitejs/plugin-react") {
        return None;
    }
    let out = code
        .replace("import react from '@vitejs/plugin-react';", "import vue from '@vitejs/plugin-vue';")
        .replace("react(),", "vue(),")
        .replace("input: 'resources/js/app.tsx'", "input: 'resources/js/app.ts'")
        .replace("dedupe: ['react', 'react-dom']", "dedupe: ['vue']");
    Some(out)
}

/// O `tsconfig.json`: os `.vue` entram no `include`.
pub(crate) fn tsconfig(code: &str) -> Option<String> {
    if code.contains("resources/js/**/*.vue") {
        return None;
    }
    let out = code.replace("\"resources/js/**/*.tsx\",", "\"resources/js/**/*.tsx\", \"resources/js/**/*.vue\",");
    (out != code).then_some(out)
}

/// Troca a entrada do frontend do esqueleto React para Vue (cada passo so age se ainda nao feito).
pub(crate) fn convert_frontend(root: &Path, console: &mut Console, skip_npm: bool) -> std::io::Result<()> {
    let js = root.join("resources").join("js");
    report(console, "resources/js/app.ts", place(&js.join("app.ts"), APP_TS, &[APP_TS_0_0_1])?);
    let html = root.join("resources").join("views").join("app.html");
    match fs::read_to_string(&html).ok().map(|h| (root_view(&h), h)) {
        Some((Some(code), _)) => {
            write(&html, &code)?;
            console.success("resources/views/app.html: the entry resources/js/app.ts and the .vue pages (without vite_react_refresh).");
        }
        Some((None, h)) if h.contains("resources/js/app.ts\"") => console.info("resources/views/app.html already loads the Vue entry."),
        _ => console.warn("Change resources/views/app.html to: {{ vite(\"resources/js/app.ts\", \"resources/js/pages/\" ~ page.component ~ \".vue\") }} (and remove {{ vite_react_refresh() }})."),
    }
    let vite = root.join("vite.config.ts");
    match fs::read_to_string(&vite).ok().map(|c| (vite_config(&c), c)) {
        Some((Some(code), _)) => {
            write(&vite, &code)?;
            console.success("vite.config.ts: @vitejs/plugin-vue, entry app.ts, dedupe ['vue'].");
        }
        Some((None, c)) if c.contains("@vitejs/plugin-vue") => console.info("vite.config.ts already uses the Vue plugin."),
        _ => console.warn("In vite.config.ts: import vue from '@vitejs/plugin-vue', vue() in the plugins, input 'resources/js/app.ts' and resolve.dedupe ['vue']."),
    }
    let ts = root.join("tsconfig.json");
    if let Some(code) = fs::read_to_string(&ts).ok().and_then(|c| tsconfig(&c)) {
        write(&ts, &code)?;
        console.success("tsconfig.json: the .vue files in include.");
    }
    let package = fs::read_to_string(root.join("package.json")).unwrap_or_default();
    if package.contains("\"@inertiajs/vue3\"") && package.contains("\"@vitejs/plugin-vue\"") {
        console.info("package.json already has vue, @inertiajs/vue3 and @vitejs/plugin-vue.");
    } else if skip_npm {
        console.warn("Missing: npm install vue @inertiajs/vue3 @vitejs/plugin-vue");
    } else {
        let npm = if cfg!(windows) { "npm.cmd" } else { "npm" };
        console.info("npm install vue @inertiajs/vue3 @vitejs/plugin-vue ...");
        match Command::new(npm).args(["install", "--no-audit", "--no-fund", "vue", "@inertiajs/vue3", "@vitejs/plugin-vue"]).current_dir(root).status() {
            Ok(s) if s.success() => console.success("vue, @inertiajs/vue3 and @vitejs/plugin-vue installed."),
            _ => console.warn("npm failed: run `npm install vue @inertiajs/vue3 @vitejs/plugin-vue` yourself."),
        }
    }
    Ok(())
}

/// O forge numa app Vue: a pagina generica e o layout em `.vue`, se faltarem.
pub(crate) fn forge_pages(root: &Path, written: &mut Vec<std::path::PathBuf>) -> std::io::Result<()> {
    let js = root.join("resources").join("js");
    for (rel, content) in [("pages/Ptah/Crud.vue", CRUD_VUE), ("ptah/PtahShell.vue", SHELL_VUE)] {
        let path = js.join(rel);
        if !path.exists() {
            write(&path, content)?;
            written.push(path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_entrada_do_esqueleto_vira_vue() {
        let html = "<head>\n        {{ vite_react_refresh() }}\n        {{ vite(\"resources/js/app.tsx\", \"resources/js/pages/\" ~ page.component ~ \".tsx\") }}\n</head>\n";
        let out = root_view(html).unwrap();
        assert!(out.contains("{{ vite(\"resources/js/app.ts\", \"resources/js/pages/\" ~ page.component ~ \".vue\") }}") && !out.contains("vite_react_refresh"), "{out}");
        assert!(root_view(&out).is_none(), "uma vez so");
        let vite = "import react from '@vitejs/plugin-react';\n    plugins: lazyPlugins(() => [\n        laravel({\n            input: 'resources/js/app.tsx',\n        }),\n        react(),\n    ]),\n    resolve: {\n        dedupe: ['react', 'react-dom'],\n    },\n";
        let v = vite_config(vite).unwrap();
        assert!(v.contains("import vue from '@vitejs/plugin-vue';") && v.contains("        vue(),\n") && v.contains("input: 'resources/js/app.ts'") && v.contains("dedupe: ['vue']"), "{v}");
        assert!(vite_config(&v).is_none());
        assert_eq!(tsconfig("\"include\": [\"resources/js/**/*.ts\", \"resources/js/**/*.tsx\", \"vite.config.ts\"]").unwrap(), "\"include\": [\"resources/js/**/*.ts\", \"resources/js/**/*.tsx\", \"resources/js/**/*.vue\", \"vite.config.ts\"]");
    }

    #[test]
    fn as_mesmas_telas_da_stack_react() {
        let names: Vec<String> = pages(true).into_iter().map(|(p, _)| p).collect();
        for want in ["ptah/PtahShell.vue", "pages/Ptah/Crud.vue", "pages/Ptah/Login.vue", "pages/Ptah/TwoFactor.vue", "pages/Ptah/Profile.vue", "pages/Ptah/Dashboard.vue", "pages/Ptah/Exports.vue", "pages/Ptah/Panel.vue", "pages/Ptah/Admin/Menu.vue", "pages/Ptah/Admin/AiModels.vue", "pages/Ptah/Admin/Settings.vue"] {
            assert!(names.iter().any(|n| n == want), "{want}");
        }
        let page = admin_page("AiModels", "PtahAiModels");
        assert!(page.contains("import { PtahAiModels } from '@ptah-ui/kit/vue';") && page.contains("layout: PtahShell") && page.contains("<PtahAiModels :locale=\"locale\" />"), "{page}");
        assert!(guest_page("PtahLogin", "O login").contains("preloadAnswers(props.answers);"));
        assert!(CRUD_VUE.contains("defineOptions({ layout: PtahShell });") && CRUD_VUE.contains("<PtahCrud :key=\"screen\""));
        assert!(SHELL_VUE.contains("from '@ptah-ui/kit/vue'") && SHELL_VUE.contains("<slot />"));
    }
}
