package com.justparla.parla.signin

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.view.View
import android.view.ViewGroup
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.zIndex
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import com.justparla.parla.Strings
import com.justparla.parla.core.AddStateView
import com.justparla.parla.core.HostConfirmView
import com.justparla.parla.core.SignInFieldKind
import com.justparla.parla.core.SignInForm
import com.justparla.parla.core.SignInFormField
import com.justparla.parla.core.WorkspaceRowView
import com.justparla.parla.theme.ParlaThemeTokens
import com.justparla.parla.theme.ParlaTokens
import com.justparla.parla.theme.personFill

private const val FIELD_MAX_LINES = 4

/**
 * Third screen (board AndroidSignIn): the core's form for one service, run
 * through the Custom Tab or the pasted fields. It only renders [state] and
 * forwards input to [controller]; the flow is the core's.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun SignInScreen(
    strings: Strings,
    providerName: String,
    state: SignInState,
    controller: SignInController,
    onOpenUrl: (String) -> Unit,
    onBack: () -> Unit,
) {
    Box(Modifier.fillMaxSize()) {
        SignInFormScreen(strings, providerName, state, controller, onOpenUrl, onBack)
        controller.web?.let { WebOverlay(strings, providerName, it, controller::closeWeb) }
    }
}

/** The app bar's title id: the workspace picker says what it is for. */
internal fun signInTitleId(phase: Phase): String = if (phase == Phase.PICKING) "signin-picker-title" else "sign-in-title"

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SignInFormScreen(
    strings: Strings,
    providerName: String,
    state: SignInState,
    controller: SignInController,
    onOpenUrl: (String) -> Unit,
    onBack: () -> Unit,
) {
    val colors = ParlaThemeTokens.colors
    Scaffold(
        containerColor = colors.bgApp,
        contentWindowInsets = WindowInsets(0),
        topBar = {
            TopAppBar(
                title = {
                    Text(
                        text = strings(signInTitleId(state.phase), mapOf("provider" to providerName)),
                        color = colors.textDefault,
                        fontSize = ParlaTokens.fontSize2xl,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.semantics { heading() },
                    )
                },
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Filled.ArrowBack,
                            contentDescription = strings("onboarding-back"),
                            tint = colors.textDefault,
                        )
                    }
                },
                colors = TopAppBarDefaults.topAppBarColors(
                    containerColor = colors.bgApp,
                    scrolledContainerColor = colors.bgApp,
                    titleContentColor = colors.textDefault,
                ),
            )
        },
        bottomBar = { ActionBar(strings, state, controller) },
    ) { inner ->
        val scroll = rememberScrollState()
        // A run's progress and failure sit below the form: bring them into view.
        LaunchedEffect(state.phase, scroll.maxValue) {
            if (state.phase == Phase.RUNNING || state.phase == Phase.FAILED) scroll.animateScrollTo(scroll.maxValue)
            if (state.phase == Phase.CONFIRMING) scroll.scrollTo(0)
        }
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(inner)
                .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal))
                .verticalScroll(scroll)
                .padding(horizontal = ParlaTokens.mobileCardMargin)
                .padding(bottom = ParlaTokens.space6),
            verticalArrangement = Arrangement.spacedBy(ParlaTokens.space6),
        ) {
            // The question replaces the form, so the host is always in sight; the form comes back on Cancel.
            val asking = state.phase == Phase.CONFIRMING
            if (state.choices.size > 1 && !asking) OptionChoices(state, controller)
            val form = state.form
            if (form != null && !asking && state.phase != Phase.DONE && state.phase != Phase.PICKING) {
                state.notice?.let { Banner(it, colors.statusInfoSoft, colors.textDefault) }
                FormBody(strings, form, state, controller, onOpenUrl)
            }
            when (state.phase) {
                Phase.RUNNING -> RunningPanel(strings, state.progress)
                Phase.CONFIRMING -> state.hostConfirm?.let { HostConfirmPanel(strings, it) }
                Phase.FAILED -> state.error?.let {
                    Banner(it, colors.statusDangerSoft, colors.statusDanger, alert = true)
                }
                Phase.PICKING -> PickerPanel(state, controller)
                Phase.DONE -> DonePanel(strings, state)
                Phase.IDLE -> Unit
            }
            Text(
                text = strings("onboarding-footer"),
                color = colors.textSubtle,
                fontSize = ParlaTokens.fontSizeSm,
            )
        }
    }
}

/**
 * The web sign-in view, full screen with a close bar while the core wants the
 * user to see it. Hidden, it stays attached at full size, invisible and under
 * the form (so it takes no taps), for loads to work. An invisible web view
 * reports a hidden page: animation frames stop and timers are throttled, so
 * the page may run slower than when shown.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun WebOverlay(strings: Strings, providerName: String, run: WebRun, onClose: () -> Unit) {
    val web = run.view ?: return
    val colors = ParlaThemeTokens.colors
    val visible = run.shown
    BackHandler(enabled = visible, onBack = onClose)
    // The view is made with a wrapper context: it gets the Activity while shown and
    // the application again when this leaves composition, so no Activity is kept.
    val activity = LocalContext.current
    DisposableEffect(run, activity) {
        run.attach(activity)
        onDispose { run.attach(null) }
    }
    Column(
        modifier = Modifier
            .zIndex(if (visible) 1f else -1f)
            .fillMaxSize()
            .then(
                if (visible) {
                    Modifier
                        .background(colors.bgApp)
                        .windowInsetsPadding(
                            WindowInsets.safeDrawing.only(WindowInsetsSides.Bottom + WindowInsetsSides.Horizontal),
                        )
                        .imePadding()
                } else {
                    Modifier
                },
            ),
    ) {
        if (visible) {
            TopAppBar(
                title = {
                    Text(
                        text = strings("sign-in-title", mapOf("provider" to providerName)),
                        color = colors.textDefault,
                        fontSize = ParlaTokens.fontSize2xl,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.semantics { heading() },
                    )
                },
                navigationIcon = {
                    IconButton(onClick = onClose) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Filled.ArrowBack,
                            contentDescription = strings("sign-in-cancel"),
                            tint = colors.textDefault,
                        )
                    }
                },
                colors = TopAppBarDefaults.topAppBarColors(
                    containerColor = colors.bgApp,
                    scrolledContainerColor = colors.bgApp,
                    titleContentColor = colors.textDefault,
                ),
            )
        }
        AndroidView(
            factory = {
                (web.parent as? ViewGroup)?.removeView(web)
                web
            },
            update = { it.visibility = if (visible) View.VISIBLE else View.INVISIBLE },
            modifier = Modifier.fillMaxSize(),
        )
    }
}

@Composable
private fun ActionBar(strings: Strings, state: SignInState, controller: SignInController) {
    val colors = ParlaThemeTokens.colors
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.bgApp)
            .windowInsetsPadding(
                WindowInsets.safeDrawing.only(WindowInsetsSides.Bottom + WindowInsetsSides.Horizontal),
            )
            .padding(horizontal = ParlaTokens.mobileCardMargin, vertical = ParlaTokens.space5),
    ) {
        val shape = RoundedCornerShape(ParlaTokens.mobileButtonRadius)
        val height = Modifier
            .fillMaxWidth()
            .heightIn(min = ParlaTokens.mobileButtonHeight)
        when (state.phase) {
            Phase.RUNNING -> OutlinedButton(
                onClick = controller::cancel,
                modifier = height,
                shape = shape,
            ) {
                Text(
                    text = strings("sign-in-cancel"),
                    color = colors.textDefault,
                    fontSize = ParlaTokens.mobileFontBody,
                    fontWeight = FontWeight.SemiBold,
                )
            }
            Phase.CONFIRMING -> HostConfirmActions(strings, controller, height, shape)
            Phase.PICKING -> PickerActions(state, controller, height, shape)
            Phase.DONE -> Unit
            else -> Button(
                onClick = controller::run,
                enabled = !state.loading,
                modifier = height,
                shape = shape,
                colors = ButtonDefaults.buttonColors(
                    containerColor = colors.accentDefault,
                    contentColor = colors.accentText,
                    disabledContainerColor = colors.accentDefault.copy(alpha = ParlaTokens.opacityDimmed),
                    disabledContentColor = colors.accentText.copy(alpha = ParlaTokens.opacityDimmed),
                ),
            ) {
                Text(
                    text = strings(
                        if (state.phase == Phase.FAILED) "mobile-signin-retry" else "sign-in-submit",
                    ),
                    fontSize = ParlaTokens.mobileFontBody,
                    fontWeight = FontWeight.SemiBold,
                    textAlign = TextAlign.Center,
                )
            }
        }
    }
}

/** The provider's other ways to sign in, named by the core. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun OptionChoices(state: SignInState, controller: SignInController) {
    val colors = ParlaThemeTokens.colors
    FlowRow(
        modifier = Modifier.selectableGroup(),
        horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space4),
        verticalArrangement = Arrangement.spacedBy(ParlaTokens.space4),
    ) {
        state.choices.forEach { choice ->
            val selected = choice.id == state.selectedId
            Box(
                contentAlignment = Alignment.Center,
                modifier = Modifier
                    .heightIn(min = ParlaTokens.space11)
                    .background(
                        if (selected) colors.accentSoft else colors.bgSurface,
                        RoundedCornerShape(ParlaTokens.radiusFull),
                    )
                    .border(
                        if (selected) ParlaTokens.mobileCardRing else Dp.Hairline,
                        if (selected) colors.borderFocus else colors.borderControl,
                        RoundedCornerShape(ParlaTokens.radiusFull),
                    )
                    .selectable(
                        selected = selected,
                        enabled = !state.running,
                        role = Role.RadioButton,
                        onClick = { controller.select(choice.id) },
                    )
                    .padding(horizontal = ParlaTokens.space6),
            ) {
                Text(
                    text = choice.label,
                    color = if (selected) colors.accentSoftText else colors.textMuted,
                    fontSize = ParlaTokens.fontSizeMd,
                    fontWeight = FontWeight.Medium,
                )
            }
        }
    }
}

@Composable
private fun FormBody(
    strings: Strings,
    form: SignInForm,
    state: SignInState,
    controller: SignInController,
    onOpenUrl: (String) -> Unit,
) {
    val colors = ParlaThemeTokens.colors
    form.help?.let {
        Text(text = it, color = colors.textMuted, fontSize = ParlaTokens.fontSizeMd)
    }
    if (form.steps.isNotEmpty()) {
        Column(verticalArrangement = Arrangement.spacedBy(ParlaTokens.space5)) {
            form.steps.forEachIndexed { index, step -> StepRow(index + 1, step) }
        }
    }
    form.warning?.let { Banner(it, colors.statusWarningSoft, colors.textDefault) }
    form.guideUrl?.let { url ->
        TextButton(
            onClick = { onOpenUrl(url) },
            modifier = Modifier.heightIn(min = ParlaTokens.space11),
            contentPadding = PaddingValues(horizontal = ParlaTokens.space0),
        ) {
            Text(
                text = strings("sign-in-guide"),
                color = colors.textLink,
                fontSize = ParlaTokens.fontSizeMd,
            )
        }
    }
    form.copy?.let { CopySnippet(strings, it) }
    form.fields.forEach { field ->
        FieldInput(
            field = field,
            value = state.values[field.id].orEmpty(),
            status = state.statuses[field.id],
            enabled = !state.running,
            onChange = { controller.edit(field.id, it) },
        )
    }
}

@Composable
private fun StepRow(number: Int, text: String) {
    val colors = ParlaThemeTokens.colors
    Row(
        horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space5),
        verticalAlignment = Alignment.Top,
    ) {
        Box(
            contentAlignment = Alignment.Center,
            modifier = Modifier
                .size(ParlaTokens.space8)
                .background(colors.accentDefault, RoundedCornerShape(ParlaTokens.radiusFull)),
        ) {
            Text(
                text = number.toString(),
                color = colors.accentText,
                fontSize = ParlaTokens.fontSizeXs,
                fontWeight = FontWeight.Bold,
            )
        }
        Text(
            text = text,
            color = colors.textDefault,
            fontSize = ParlaTokens.fontSizeLg,
            modifier = Modifier.weight(1f),
        )
    }
}

@Composable
private fun FieldInput(
    field: SignInFormField,
    value: String,
    status: String?,
    enabled: Boolean,
    onChange: (String) -> Unit,
) {
    val colors = ParlaThemeTokens.colors
    val secret = field.kind == SignInFieldKind.SECRET
    Column(verticalArrangement = Arrangement.spacedBy(ParlaTokens.space3)) {
    // The label wraps in full above the field; the field keeps it for screen readers.
    Text(
        text = field.label,
        color = colors.textMuted,
        fontSize = ParlaTokens.fontSizeMd,
        modifier = Modifier.clearAndSetSemantics { },
    )
    OutlinedTextField(
        value = value,
        onValueChange = onChange,
        enabled = enabled,
        modifier = Modifier.fillMaxWidth().semantics { contentDescription = field.label },
        singleLine = secret,
        minLines = 1,
        maxLines = if (secret) 1 else FIELD_MAX_LINES,
        visualTransformation = if (secret) PasswordVisualTransformation() else VisualTransformation.None,
        keyboardOptions = KeyboardOptions(
            keyboardType = keyboardFor(field.kind),
            autoCorrectEnabled = false,
        ),
        shape = RoundedCornerShape(ParlaTokens.radiusMd),
        supportingText = status?.let {
            { Text(text = it, color = colors.statusSuccess, fontSize = ParlaTokens.fontSizeXs) }
        },
        colors = OutlinedTextFieldDefaults.colors(
            focusedTextColor = colors.textDefault,
            unfocusedTextColor = colors.textDefault,
            disabledTextColor = colors.textMuted,
            focusedBorderColor = colors.borderFocus,
            unfocusedBorderColor = colors.borderControl,
            focusedLabelColor = colors.textMuted,
            unfocusedLabelColor = colors.textMuted,
            cursorColor = colors.accentDefault,
        ),
    )
    }
}

/** The keyboard the core's field kind asks for; only a secret is masked. */
internal fun keyboardFor(kind: SignInFieldKind): KeyboardType = when (kind) {
    SignInFieldKind.TEXT -> KeyboardType.Text
    SignInFieldKind.URL -> KeyboardType.Uri
    SignInFieldKind.EMAIL -> KeyboardType.Email
    SignInFieldKind.SECRET -> KeyboardType.Password
}

@Composable
private fun CopySnippet(strings: Strings, snippet: String) {
    val colors = ParlaThemeTokens.colors
    val context = LocalContext.current
    val shape = RoundedCornerShape(ParlaTokens.radiusMd)
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.codeBg, shape)
            .border(Dp.Hairline, colors.codeBorder, shape)
            .padding(ParlaTokens.space5),
        verticalArrangement = Arrangement.spacedBy(ParlaTokens.space0),
    ) {
        Text(
            modifier = Modifier.horizontalScroll(rememberScrollState()),
            text = snippet,
            color = colors.codeText,
            fontFamily = FontFamily.Monospace,
            fontSize = ParlaTokens.fontSizeXs,
            softWrap = false,
        )
        TextButton(
            onClick = { copyToClipboard(context, snippet) },
            modifier = Modifier
                .heightIn(min = ParlaTokens.space11)
                .semantics { contentDescription = strings("mobile-signin-copy-label") },
            contentPadding = PaddingValues(horizontal = ParlaTokens.space0),
        ) {
            Text(
                text = strings("sign-in-copy"),
                color = colors.textLink,
                fontSize = ParlaTokens.fontSizeMd,
            )
        }
    }
}

private fun copyToClipboard(context: Context, text: String) {
    val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
    clipboard.setPrimaryClip(ClipData.newPlainText("", text))
}

@Composable
private fun Banner(
    text: String,
    background: Color,
    foreground: Color,
    alert: Boolean = false,
) {
    Text(
        text = text,
        color = foreground,
        fontSize = ParlaTokens.fontSizeMd,
        modifier = Modifier
            .fillMaxWidth()
            .background(background, RoundedCornerShape(ParlaTokens.radiusMd))
            .padding(ParlaTokens.space5)
            .then(if (alert) Modifier.semantics { liveRegion = LiveRegionMode.Assertive } else Modifier),
    )
}

@Composable
private fun RunningPanel(strings: Strings, progress: String?) {
    val colors = ParlaThemeTokens.colors
    Row(
        horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space5),
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.bgSurface, RoundedCornerShape(ParlaTokens.radiusXl))
            .padding(ParlaTokens.mobileCardPadding)
            .semantics { liveRegion = LiveRegionMode.Polite },
    ) {
        CircularProgressIndicator(
            modifier = Modifier.size(ParlaTokens.space8),
            color = colors.accentDefault,
            strokeWidth = ParlaTokens.space2,
        )
        Text(
            text = progress ?: strings("sign-in-waiting"),
            color = colors.textDefault,
            fontSize = ParlaTokens.fontSizeLg,
            modifier = Modifier.weight(1f),
        )
    }
}

/** Names the host the browser would open, whole and wrapped, read out as one alert. */
@Composable
private fun HostConfirmPanel(strings: Strings, confirm: HostConfirmView) {
    val colors = ParlaThemeTokens.colors
    val args = mapOf("typed" to confirm.typed, "host" to confirm.host)
    val hint = strings("mobile-signin-other-host-hint")
    val spoken = strings("mobile-signin-other-host-label", args) + ". " + hint
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.bgSurface, RoundedCornerShape(ParlaTokens.radiusXl))
            .padding(ParlaTokens.mobileCardPadding)
            .clearAndSetSemantics {
                contentDescription = spoken
                liveRegion = LiveRegionMode.Assertive
            },
        verticalArrangement = Arrangement.spacedBy(ParlaTokens.space5),
    ) {
        Text(
            text = strings("mobile-signin-other-host", args),
            color = colors.textDefault,
            fontSize = ParlaTokens.fontSizeLg,
        )
        Text(
            text = confirm.host,
            color = colors.textDefault,
            fontFamily = FontFamily.Monospace,
            fontSize = ParlaTokens.fontSizeXl,
            fontWeight = FontWeight.Bold,
        )
        Text(text = hint, color = colors.textMuted, fontSize = ParlaTokens.fontSizeMd)
    }
}

@Composable
private fun HostConfirmActions(
    strings: Strings,
    controller: SignInController,
    height: Modifier,
    shape: RoundedCornerShape,
) {
    val colors = ParlaThemeTokens.colors
    Column(verticalArrangement = Arrangement.spacedBy(ParlaTokens.space4)) {
        Button(
            onClick = controller::acceptHost,
            modifier = height,
            shape = shape,
            colors = ButtonDefaults.buttonColors(
                containerColor = colors.accentDefault,
                contentColor = colors.accentText,
            ),
        ) {
            Text(
                text = strings("mobile-continue"),
                fontSize = ParlaTokens.mobileFontBody,
                fontWeight = FontWeight.SemiBold,
            )
        }
        OutlinedButton(onClick = controller::cancel, modifier = height, shape = shape) {
            Text(
                text = strings("sign-in-cancel"),
                color = colors.textDefault,
                fontSize = ParlaTokens.mobileFontBody,
                fontWeight = FontWeight.SemiBold,
            )
        }
    }
}

/** Minimal end state until the workspace picker (S3) replaces it. */
@Composable
private fun DonePanel(strings: Strings, state: SignInState) {
    val colors = ParlaThemeTokens.colors
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.bgSurface, RoundedCornerShape(ParlaTokens.radiusXl))
            .padding(ParlaTokens.mobileCardPadding)
            .semantics { liveRegion = LiveRegionMode.Polite },
        verticalArrangement = Arrangement.spacedBy(ParlaTokens.space4),
    ) {
        Text(
            text = strings("mobile-signin-done"),
            color = colors.textDefault,
            fontSize = ParlaTokens.fontSizeXl,
            fontWeight = FontWeight.SemiBold,
            modifier = Modifier.semantics { heading() },
        )
        state.candidates.forEach {
            Text(text = it.name, color = colors.textMuted, fontSize = ParlaTokens.fontSizeMd)
        }
    }
}

/** The core's workspace list: rows, ticks and texts all come from the picker. */
@Composable
private fun PickerPanel(state: SignInState, controller: SignInController) {
    Column(verticalArrangement = Arrangement.spacedBy(ParlaTokens.space4)) {
        state.pickerRows.forEach { PickerRow(it, controller::toggle) }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun PickerRow(row: WorkspaceRowView, onToggle: (String) -> Unit) {
    val colors = ParlaThemeTokens.colors
    val shape = RoundedCornerShape(ParlaTokens.radiusXl)
    Row(
        horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space5),
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = ParlaTokens.space11)
            .background(colors.bgSurface, shape)
            .toggleable(
                value = row.selected,
                enabled = row.enabled,
                role = Role.Checkbox,
                onValueChange = { onToggle(row.id) },
            )
            .padding(ParlaTokens.mobileCardPadding),
    ) {
        Box(
            contentAlignment = Alignment.Center,
            modifier = Modifier
                .size(ParlaTokens.space11)
                .background(personFill(row.name), RoundedCornerShape(ParlaTokens.radiusMd)),
        ) {
            Text(
                text = row.initials,
                color = colors.avatarText,
                fontSize = ParlaTokens.fontSizeMd,
                fontWeight = FontWeight.Bold,
            )
        }
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(ParlaTokens.space1),
        ) {
            Text(
                text = row.name,
                color = colors.textDefault,
                fontSize = ParlaTokens.fontSizeLg,
                fontWeight = FontWeight.SemiBold,
            )
            Text(text = row.domain, color = colors.textMuted, fontSize = ParlaTokens.fontSizeMd)
            if (row.badges.isNotEmpty()) {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space2)) {
                    row.badges.forEach { badge ->
                        Text(
                            text = badge,
                            color = colors.textMuted,
                            fontSize = ParlaTokens.fontSizeXs,
                            modifier = Modifier
                                .border(Dp.Hairline, colors.borderControl, RoundedCornerShape(ParlaTokens.radiusFull))
                                .padding(horizontal = ParlaTokens.space4, vertical = ParlaTokens.space1),
                        )
                    }
                }
            }
            row.status?.let {
                Text(
                    text = it,
                    color = if (row.statusIsError) colors.statusDanger else colors.textMuted,
                    fontSize = ParlaTokens.fontSizeSm,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
        }
        if (row.addState == AddStateView.SIGNING_IN) {
            CircularProgressIndicator(
                modifier = Modifier.size(ParlaTokens.space8),
                color = colors.accentDefault,
                strokeWidth = ParlaTokens.space2,
            )
        }
        // The row is the control; the box only shows the state.
        Checkbox(
            checked = row.selected,
            onCheckedChange = null,
            enabled = row.enabled,
            colors = CheckboxDefaults.colors(
                checkedColor = colors.accentDefault,
                checkmarkColor = colors.accentText,
                uncheckedColor = colors.borderControl,
            ),
        )
    }
}

@Composable
private fun PickerActions(
    state: SignInState,
    controller: SignInController,
    height: Modifier,
    shape: RoundedCornerShape,
) {
    val colors = ParlaThemeTokens.colors
    Column(verticalArrangement = Arrangement.spacedBy(ParlaTokens.space4)) {
        Button(
            onClick = controller::confirmPicker,
            enabled = state.canConfirm,
            modifier = height,
            shape = shape,
            colors = ButtonDefaults.buttonColors(
                containerColor = colors.accentDefault,
                contentColor = colors.accentText,
                disabledContainerColor = colors.accentDefault.copy(alpha = ParlaTokens.opacityDimmed),
                disabledContentColor = colors.accentText.copy(alpha = ParlaTokens.opacityDimmed),
            ),
        ) {
            Text(
                text = state.confirmLabel,
                fontSize = ParlaTokens.mobileFontBody,
                fontWeight = FontWeight.SemiBold,
                textAlign = TextAlign.Center,
            )
        }
        if (state.canSkip) {
            OutlinedButton(onClick = controller::skipPicker, modifier = height, shape = shape) {
                Text(
                    text = state.skipLabel,
                    color = colors.textDefault,
                    fontSize = ParlaTokens.mobileFontBody,
                    fontWeight = FontWeight.SemiBold,
                )
            }
        }
        OutlinedButton(onClick = controller::cancelPicker, modifier = height, shape = shape) {
            Text(
                text = state.cancelLabel,
                color = colors.textDefault,
                fontSize = ParlaTokens.mobileFontBody,
                fontWeight = FontWeight.SemiBold,
            )
        }
    }
}
