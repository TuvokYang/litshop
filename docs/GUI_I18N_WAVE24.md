# GUI compact semantic localization (Wave24)

Separate embedded zh-CN/en-US JSON resources are keyed by stable UI semantics, not
translated text. Shared native command controls receive typed ActionText:
`i18n::action(key)` gives a compact label, complete native tooltip and selected
state; `i18n::text(key)` gives full localized menu/field/review text;
`i18n::compact(key)` is for compact component controls. `i18n::data(...)` is
an explicit exception for a user title, collection, document identifier,
search snippet, saved search name or other content row. Never translate or
shorten that content into an action label.

All catalog compact zh labels are two characters; compact English labels are
one token. Long command meanings remain in natural-language full tooltips and
existing explicit confirmation/review dialogs. Destructive actions retain their
existing reviewed command paths and do not acquire new permissions. There is
no claim of independent platform screen-reader support; GPUI shared controls
retain native keyboard focus and full tooltips.

The compact sync action is **同步 / Sync** (not 执行同步). Ordinary desktop
menus, common item types/table/inspector fields, metadata field names, the
shared command surfaces, and settings navigation/field labels are migrated.
The code uses the same language as gpui-component, whose English resource
is keyed `en` rather than `en-US`.

## Language setting

Open Settings → General (通用) → Language (语言). Choose 简体中文 or English.
The choice is saved atomically as the application-local `gui-locale` file
under LOCALAPPDATA/litshop (Windows) or XDG_CONFIG_HOME/litshop /
HOME/.config/litshop (other platforms). It is not stored in a literature
unit, library index or WebDAV synchronization state. Saving a preference
inside the current library is refused. Restart the desktop application to
apply the language consistently to all native controls and components.
Startup override syntax:

    litshop-gui --locale=en-US /path/to/library
    litshop-gui --locale zh-CN /path/to/library

Explicit option precedes the saved preference; environment LIT_LOCALE is a
startup default if neither exists; unsupported or unavailable language
defaults to zh-CN. Existing library/.lit positional startup remains supported.

## Coverage and tests

`python3 crates/litshop-gui/tools/check_i18n.py --report result.json` is the
source-level audit: exact key parity, compact label bounds, zero unlocalized
direct shared action literals, exact sync label, fixed menu/settings literal
checks and explicit user-data row exemptions. Typed resource and app-local
preference tests are included in Rust. No Cargo build/test claimed until
the coordinated native build gate. Translation is not complete for every
status/error string, detailed security explanations, prompts, generated
diagnostics or reader/backend text. The static audit reports remaining
direct Chinese text candidates by filename/line; user content is not
considered a translation defect.

Rebase onto newer native inspector/reader work by retaining the newer
semantics and using the same central resource keys. `field.*` names are
full labels, not command words; `metadata_label` and `item_type_label`
provide current known display aliases without translating stored values.
