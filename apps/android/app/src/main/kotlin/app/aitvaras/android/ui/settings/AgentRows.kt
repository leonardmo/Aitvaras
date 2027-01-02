package app.aitvaras.android.ui.settings

import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Intent
import android.net.Uri
import android.os.PersistableBundle
import androidx.annotation.DrawableRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import app.aitvaras.android.R
import app.aitvaras.android.session.CardInputs
import app.aitvaras.android.session.LocalModels
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.SignInSpot
import app.aitvaras.android.session.SignIns
import app.aitvaras.android.session.id
import app.aitvaras.android.session.site
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.Ask
import app.aitvaras.android.ui.AskText
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.Group
import app.aitvaras.android.ui.GroupNote
import app.aitvaras.android.ui.LineButton
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.MenuRow
import app.aitvaras.android.ui.Next
import app.aitvaras.android.ui.Option
import app.aitvaras.android.ui.Segments
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.TextDialog
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.WellField
import app.aitvaras.android.ui.activity.WaitingCardView
import app.aitvaras.android.ui.chat.QuietLine
import app.aitvaras.android.ui.chat.SecretField
import app.aitvaras.android.ui.chat.command
import app.aitvaras.android.ui.chat.title
import app.aitvaras.android.ui.drawable
import app.aitvaras.android.ui.rememberField
import app.aitvaras.tokens.AitvarasTokens as T
import kotlinx.coroutines.delay
import uniffi.aitvaras_viewmodels.AgentAccount
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.LoginRow
import uniffi.aitvaras_viewmodels.LoginStage
import uniffi.aitvaras_viewmodels.SignInCli
import uniffi.aitvaras_viewmodels.SignInState
import uniffi.aitvaras_viewmodels.ToolRow

/** The code servers' CLIs, which run no chats. */
private val forges = setOf(SignInCli.GIT_HUB, SignInCli.GIT_LAB)

val ChatAgent.cli get() = if (this == ChatAgent.CODEX) SignInCli.CODEX else SignInCli.CLAUDE_CODE

/** The agents of a device: each account with its sign-in, then Add agent (agents.md, "Account profiles"). */
@Composable
fun AgentRows(session: Session, device: PairedDevice) {
    val details = device.details ?: return
    val signIns = device.signIns(session)
    var options by remember { mutableStateOf<AgentAccount?>(null) }
    var renaming by remember { mutableStateOf<AgentAccount?>(null) }
    var removing by remember { mutableStateOf<AgentAccount?>(null) }
    var adding by remember { mutableStateOf(session.markedSetting == Session.ADD_AGENT) }
    Group(title = "Agents") {
        for (account in details.accounts) AccountRow(
            session, device, signIns, account.title, SignInSpot(account.agent.cli, account.id), account.id, account.state, account.problem, account.modelsProblem,
        ) { options = account }
        for (forge in details.clis.filter { it.cli in forges && it.state != SignInState.MISSING }) {
            val requests = if (forge.cli == SignInCli.GIT_LAB) "merge" else "pull"
            AccountRow(session, device, signIns, forge.title, SignInSpot(forge.cli, null), null, forge.state, forge.problem, null, R.drawable.sym_commit, "For $requests requests and private repositories")
        }
        details.pi?.let { pi ->
            ListRow("Pi", if (pi.found) "Version ${pi.version}. Comes with Aitvaras, for local models." else "Missing from Aitvaras on ${device.row.name}, so local models can't run there.", symbol = R.drawable.sym_extension)
        }
        ListRow("Add agent", if (details.accounts.isEmpty() && !(LocalModels.only(details) && LocalModels.mayRun(details.modelServers))) "Chats on ${device.row.name} need one." else "", symbol = R.drawable.sym_add, onClick = { adding = true }) { Next() }
    }
    options?.let { account ->
        Sheet(account.title, { options = null }) {
            MenuRow("Rename", R.drawable.sym_edit) {
                options = null
                renaming = account
            }
            MenuRow("Remove…", R.drawable.sym_delete, danger = true) {
                options = null
                removing = account
            }
        }
    }
    renaming?.let { account ->
        TextDialog("Rename ${account.title}", account.name, 60, "Name, such as Work", close = { renaming = null }) {
            if (it.isNotEmpty()) session.act { device.core.renameAgent(account.id, it) }
        }
    }
    removing?.let { account ->
        Ask(
            "Remove ${account.title}?", { removing = null },
            confirm = {
                AitvarasButton("Remove", kind = ButtonKind.DestructiveConfirm) {
                    removing = null
                    session.act { device.core.removeAgent(account.id) }
                }
            },
        ) { AskText("It's signed out and new chats can't use it. Its chats stay readable.") }
    }
    if (adding) AddAgent(session, device) {
        adding = false
        // Coming back to this page adds nothing.
        if (session.markedSetting == Session.ADD_AGENT) session.openSettings(device.id)
    }
}

/**
 * One account, and everything about signing it in: the row grows with the site, the code and what went wrong, and is a plain
 * row again after (devices-and-sign-in.md, "Signing in an agent").
 */
@Composable
internal fun AccountRow(
    session: Session, device: PairedDevice, signIns: SignIns, title: String, spot: SignInSpot, account: String?, state: SignInState, unchecked: String?, unlisted: String?,
    @DrawableRes symbol: Int = R.drawable.sym_cloud, about: String = "", options: (() -> Unit)? = null,
) = Column {
    val signIn = signIns.of(spot, state, unchecked, unlisted)
    val busy = signIn.login != null || signIns.isStarting(spot)
    ListRow(
        title,
        when {
            busy -> "Signing in…"
            // Takes the state's place, with Try Again beside it.
            signIn.checksAgain -> signIn.problem.orEmpty()
            state == SignInState.SIGNED_IN -> about.ifEmpty { "Signed in" }
            state == SignInState.SIGNED_OUT -> about.ifEmpty { "Not signed in" }
            state == SignInState.API_KEY -> "Signed in with an API key. Sign In switches to your subscription."
            state == SignInState.MISSING -> "Not installed"
            // Not checked yet: never shown as signed out.
            else -> "Checking…"
        },
        symbol = symbol, onClick = options,
    ) {
        if (busy) Unit
        else if (signIn.checksAgain) AitvarasButton("Try Again", small = true, onClick = { signIns.checkAgain() })
        else if (state == SignInState.API_KEY || state == SignInState.SIGNED_OUT) {
            AitvarasButton(if (signIn.problem == null) "Sign In…" else "Try Again", small = true) { signIns.start(spot, account) }
        }
    }
    val problem = signIn.problem.takeUnless { signIn.checksAgain }
    if (problem != null || signIn.login != null) Column(
        Modifier.fillMaxWidth().padding(start = T.Space.md, end = T.Space.md, bottom = T.Space.md), verticalArrangement = Arrangement.spacedBy(T.Space.lg),
    ) {
        if (problem != null) SignInTrouble(problem)
        signIn.login?.let { login -> key(login.id) { SignInSteps(session, device, signIns, spot, login) } }
    }
}

@Composable
private fun SignInTrouble(text: String) = QuietLine(R.drawable.sym_error, text, wraps = true, tint = T.Color.State.failed())

/** How the device whose report named [tools] installs it. A tool goes by its program's name there, not by its title. */
internal fun ChatAgent.installCommand(tools: List<ToolRow>) = tools.firstOrNull { it.name == id }?.install

@Composable
private fun AddAgent(session: Session, device: PairedDevice, close: () -> Unit) {
    val details = device.details ?: return
    var agent by remember { mutableStateOf(ChatAgent.CLAUDE_CODE) }
    var name by remember { mutableStateOf("") }
    var adding by remember { mutableStateOf(false) }
    val cli = details.clis.firstOrNull { it.cli == agent.cli }
    val program = details.programs.orEmpty().firstOrNull { it.agent == agent }
    val needsName = details.accounts.any { it.agent == agent }
    Sheet("Add an agent on ${device.row.name}", close) {
        Segments(listOf(ChatAgent.CLAUDE_CODE, ChatAgent.CODEX).map { Option(it, it.title) }, agent) { agent = it }
        Column(Modifier.padding(top = 14.dp), verticalArrangement = Arrangement.spacedBy(T.Space.md)) {
            if (cli?.state == SignInState.MISSING && program?.offersInstall == true) {
                AgentInstall(session, device, program)
            } else if (cli?.state == SignInState.MISSING) {
                Text("${agent.title} isn't installed on ${device.row.name}. Install it there, then come back.", color = T.Color.Text.secondary(), style = TypeRole.Body.style())
                agent.installCommand(details.tools)?.let { command ->
                    SelectionContainer { Text(command, color = T.Color.Text.primary(), style = TypeRole.Footnote.style().copy(fontFamily = FontFamily.Monospace)) }
                }
            } else if (needsName) {
                var field by rememberField(name)
                WellField(field, "Name, such as Work") {
                    field = it
                    name = it.text.take(60)
                }
                GroupNote("${agent.title} is set up here already. This adds another account.")
            }
            AitvarasButton(
                "Add", Modifier.fillMaxWidth(), ButtonKind.Primary,
                enabled = !adding && cli != null && cli.state != SignInState.MISSING && (!needsName || name.isNotBlank()),
            ) {
                adding = true
                session.act {
                    try {
                        device.signIns(session).add(agent, if (needsName) name.trim() else "")
                        close()
                    } finally {
                        adding = false
                    }
                }
            }
        }
    }
}

/** A sign-in in progress. The device's own CLI signs in; the row only carries the link and the code, and nothing opens without a tap (D13). */
@Composable
private fun SignInSteps(session: Session, device: PairedDevice, signIns: SignIns, spot: SignInSpot, login: LoginRow) {
    val inputs = remember { CardInputs() }
    when (login.stage) {
        LoginStage.APPROVAL -> {
            // The card's Deny does the same as Cancel.
            signIns.card(login)?.let { return WaitingCardView(session, device, it, inputs) }
            Text("Waiting for approval on ${device.row.name}.", color = T.Color.Text.secondary(), style = TypeRole.Body.style())
        }
        LoginStage.STARTING -> Text("Starting ${login.title} on ${device.row.name}…", color = T.Color.Text.secondary(), style = TypeRole.Body.style())
        else -> return SignInPage(session, signIns, spot, login)
    }
    AitvarasButton("Cancel", Modifier.fillMaxWidth()) { signIns.cancel(spot, login) }
}

/** The site before the browser opens, the code to type there or to bring back, and the ways on. */
@Composable
private fun SignInPage(session: Session, signIns: SignIns, spot: SignInSpot, login: LoginRow) {
    val context = LocalContext.current
    var code by remember { mutableStateOf("") }
    var wantsCode by remember { mutableStateOf(false) }
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(Unit) {
        while (true) {
            delay(30_000)
            now = System.currentTimeMillis()
        }
    }
    fun browse(link: String) {
        if (!SignIns.isWebLink(link)) return
        try {
            context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(link)).addCategory(Intent.CATEGORY_BROWSABLE))
        } catch (_: ActivityNotFoundException) {
            session.lastError = "This phone has no browser to open the sign-in page."
        }
    }
    val offersBrowser = signIns.offersBrowser(login)
    // Without a way back the page would lead nowhere: the code route opens by itself.
    val usesCode = login.acceptsCode && (wantsCode || !offersBrowser)
    signIns.problem(login)?.let { SignInTrouble(it) }
    login.site(usesCode)?.let { host ->
        val left = (login.expiresMs.toLong() - now) / 60_000
        val advice = if (usesCode) "Open the page, sign in, and paste the code it shows." else if (login.deviceCode == null) "Sign in there, then come back." else "Sign in there and enter this code."
        Column(verticalArrangement = Arrangement.spacedBy(T.Space.xs)) {
            Text(host, color = T.Color.Text.primary(), style = TypeRole.Title3.style(T.FontWeight.semibold))
            Text("$advice ${if (left > 1) "This expires in $left minutes." else "This expires soon."}", color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
        }
    }
    login.deviceCode?.let { shown ->
        ListRow(shown, "The code the page asks for", mono = true) {
            LineButton("Copy") {
                val clip = ClipData.newPlainText("Sign-in code", shown)
                clip.description.extras = PersistableBundle().apply { putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true) }
                context.getSystemService(ClipboardManager::class.java).setPrimaryClip(clip)
            }
        }
    }
    if (usesCode) SecretField("Code from the website", code) { code = it }
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(T.Space.sm)) {
        if (usesCode) {
            login.fallbackLink?.let { link -> AitvarasButton("Open Page", Modifier.fillMaxWidth(), if (code.isBlank()) ButtonKind.Primary else ButtonKind.Secondary) { browse(link) } }
            AitvarasButton("Continue", Modifier.fillMaxWidth(), if (code.isBlank()) ButtonKind.Secondary else ButtonKind.Primary, enabled = code.isNotBlank()) {
                val sent = code
                // The code never stays on screen or in state.
                code = ""
                signIns.paste(spot, login, sent)
            }
        } else if (offersBrowser && login.link != null) {
            AitvarasButton("Open in Browser", Modifier.fillMaxWidth(), ButtonKind.Primary) { session.act { signIns.open(login, ::browse) } }
        }
        AitvarasButton("Cancel", Modifier.fillMaxWidth()) { signIns.cancel(spot, login) }
        if (usesCode && offersBrowser) LineButton("Use the Browser Instead") { wantsCode = false }
        else if (login.acceptsCode && !usesCode) LineButton("Use a Code Instead") { wantsCode = true }
    }
}
