package com.justparla.parla.signin

import android.annotation.SuppressLint
import android.content.Context
import android.content.MutableContextWrapper
import android.graphics.Bitmap
import android.net.Uri
import android.os.Message
import android.view.View
import android.view.ViewGroup
import android.webkit.CookieManager
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebStorage
import android.webkit.WebView
import android.webkit.WebViewDatabase
import android.webkit.WebViewClient
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.webkit.WebMessageCompat
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import com.justparla.parla.core.CookiesResult
import com.justparla.parla.core.EvalResult
import com.justparla.parla.core.SignInSessionInterface
import com.justparla.parla.core.WebCookie
import java.util.concurrent.atomic.AtomicBoolean

/**
 * The in-app web sign-in view over [WebView]. The core drives it through
 * [com.justparla.parla.core.SignInWebView] from any thread, so every call is
 * posted to the main thread with [post]. Nothing here logs a URL, a cookie or
 * a script result: they can carry a one-time login link or a session secret.
 *
 * The view is built in [bind], once the core returned the session (its setup
 * is read from it), over a [MutableContextWrapper]: [attach] swaps in the
 * Activity while the screen shows it and the application context otherwise, so
 * no Activity outlives a configuration change. [done] tears everything down and
 * is idempotent.
 */
internal class WebSignInHost(
    appContext: Context,
    private val post: (Runnable) -> Unit,
) : WebRun {
    private val finished = AtomicBoolean(false)
    private val context: Context = appContext.applicationContext
    private val wrapper = MutableContextWrapper(context)
    /** Set once the view was built: only then does [done] own browser data to clear. */
    private var built = false

    /** The throwaway view of the last new-window request, until it is consumed. */
    private var probe: WebView? = null

    /** Origins (`https://host`) the view reached, so the cookie read can ask for them. */
    private val visited = LinkedHashSet<String>()

    override var view: View? by mutableStateOf(null)
        private set
    override var shown: Boolean by mutableStateOf(false)
        private set

    override fun attach(activity: Context?) {
        wrapper.baseContext = activity ?: context
    }

    @SuppressLint("SetJavaScriptEnabled")
    override fun bind(session: SignInSessionInterface) {
        if (finished.get()) return
        val setup = session.webSetup()
        if (setup == null) {
            session.webClosed()
            return
        }
        clearBrowserData()
        val origins = setup.allowedMessageOrigins.toSet()
        visited += origins
        val web = WebView(wrapper)
        built = true
        // A process that died mid sign-in may have left a cache or history behind.
        web.clearCache(true)
        web.clearHistory()
        setup.userAgent?.let { web.settings.userAgentString = it }
        web.settings.javaScriptEnabled = true
        web.settings.domStorageEnabled = true
        web.settings.setSupportMultipleWindows(true)
        web.settings.javaScriptCanOpenWindowsAutomatically = false
        web.settings.allowFileAccess = false
        web.settings.allowContentAccess = false
        CookieManager.getInstance().setAcceptThirdPartyCookies(web, true)
        // Both features are checked before the web option is offered (supported()).
        setup.initScripts.forEach { WebViewCompat.addDocumentStartJavaScript(web, it, origins) }
        WebViewCompat.addWebMessageListener(web, setup.messageHandler, origins) { _, message: WebMessageCompat, source: Uri, _, _ ->
            val data = message.data
            if (data != null && !finished.get()) session.scriptMessage(source.toString(), data)
        }
        web.webViewClient = Client(session)
        web.webChromeClient = Chrome(session, web)
        view = web
    }

    override fun load(url: String) = onMain { (view as? WebView)?.loadUrl(url) }

    override fun eval(script: String, done: EvalResult) {
        onMain(onSkipped = { done.fail("no view") }) {
            val web = view as? WebView
            if (web == null) done.fail("no view") else web.evaluateJavascript(script) { raw -> done.resolveJson(raw) }
        }
    }

    override fun cookies(done: CookiesResult) {
        onMain(onSkipped = { done.fail("no view") }) {
            val manager = CookieManager.getInstance()
            val all = ArrayList<WebCookie>()
            val seen = HashSet<String>()
            for (origin in visited) {
                val host = Uri.parse(origin).host ?: continue
                for (cookie in parseCookieHeader(host, manager.getCookie(origin))) {
                    if (seen.add(cookie.domain + "\u0000" + cookie.name)) all += cookie
                }
            }
            done.resolve(all)
        }
    }

    override fun setVisible(visible: Boolean) = onMain { this.shown = visible }

    override fun done() {
        if (!finished.compareAndSet(false, true)) return
        // `finished` is set first: every call posted from now on is skipped, and
        // the teardown itself must not be skipped.
        post(Runnable {
            val web = view as? WebView
            view = null
            shown = false
            probe?.let { destroyProbe(it) }
            probe = null
            wrapper.baseContext = context
            visited.clear()
            if (web != null) {
                (web.parent as? ViewGroup)?.removeView(web)
                web.stopLoading()
                web.clearCache(true)
                web.clearHistory()
                web.webViewClient = WebViewClient()
                web.webChromeClient = null
                web.destroy()
            }
            // A host that was never bound owns nothing: a late teardown of a
            // superseded session must not wipe a live session's cookies.
            if (built) clearBrowserData()
        })
    }

    private fun onMain(onSkipped: () -> Unit = {}, block: () -> Unit) {
        post(Runnable { if (finished.get()) onSkipped() else block() })
    }

    private fun clearBrowserData() {
        CookieManager.getInstance().apply {
            removeAllCookies(null)
            flush()
        }
        WebStorage.getInstance().deleteAllData()
        @Suppress("DEPRECATION")
        WebViewDatabase.getInstance(context).apply {
            clearHttpAuthUsernamePassword()
            clearFormData()
        }
    }

    private fun destroyProbe(p: WebView) {
        p.stopLoading()
        p.webViewClient = WebViewClient()
        p.destroy()
    }

    private inner class Client(private val session: SignInSessionInterface) : WebViewClient() {
        override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
            // Subframes (third-party iframes) are allowed without asking the core.
            if (!request.isForMainFrame) return false
            return !session.shouldLoad(request.url.toString())
        }

        override fun onPageFinished(view: WebView, url: String?) {
            if (url == null || finished.get()) return
            val u = Uri.parse(url)
            val host = u.host
            if (u.scheme == "https" && host != null) visited += "https://$host"
            session.pageLoaded(url)
        }
    }

    private inner class Chrome(
        private val session: SignInSessionInterface,
        private val main: WebView,
    ) : WebChromeClient() {
        override fun onCreateWindow(view: WebView, isDialog: Boolean, isUserGesture: Boolean, resultMsg: Message): Boolean {
            // Only a user's tap may open a window; the page never gets a second one.
            if (!isUserGesture) return false
            val transport = resultMsg.obj as? WebView.WebViewTransport ?: return false
            probe?.let { destroyProbe(it) }
            val created = WebView(context)
            // The probe only records the target: it must never load it itself.
            created.settings.blockNetworkLoads = true
            probe = created
            var handled = false
            fun target(url: String) {
                if (handled || url == "about:blank") return
                handled = true
                // Destroy after the callback returns; the page never sees a second window.
                post(Runnable {
                    if (probe === created) probe = null
                    destroyProbe(created)
                    if (!finished.get() && session.newWindow(url)) main.loadUrl(url)
                })
            }
            created.webViewClient = object : WebViewClient() {
                override fun shouldOverrideUrlLoading(v: WebView, request: WebResourceRequest): Boolean {
                    target(request.url.toString())
                    return true
                }

                override fun onPageStarted(v: WebView, url: String, favicon: Bitmap?) = target(url)
            }
            transport.webView = created
            resultMsg.sendToTarget()
            return true
        }
    }

    companion object {
        /** Both features the capture needs; without them the web option is not offered. */
        fun supported(): Boolean =
            WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT) &&
                WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)

        /**
         * `CookieManager.getCookie` header (`a=1; b=2`, HTTP-only included) as
         * cookies of [host]. The core matches `domain` by suffix on a provider
         * host (a leading dot is ignored), and a cookie set for `.example.com`
         * is returned for any host under it, so the host read is a valid domain.
         * A value can hold `=`; an entry without a name is skipped.
         */
        internal fun parseCookieHeader(host: String, header: String?): List<WebCookie> =
            header.orEmpty().split(';').mapNotNull { part ->
                val at = part.indexOf('=')
                val name = (if (at < 0) "" else part.substring(0, at)).trim()
                if (name.isEmpty()) null else WebCookie(name, host, part.substring(at + 1).trim())
            }
    }
}
