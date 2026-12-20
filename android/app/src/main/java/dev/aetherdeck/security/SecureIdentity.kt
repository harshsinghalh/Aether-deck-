package dev.aetherdeck.security

import android.app.Activity
import android.content.Context
import android.content.pm.PackageManager
import android.hardware.biometrics.BiometricManager
import android.hardware.biometrics.BiometricPrompt
import android.os.Build
import android.os.CancellationSignal
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyInfo
import android.security.keystore.KeyProperties
import android.security.keystore.StrongBoxUnavailableException
import java.math.BigInteger
import java.nio.ByteBuffer
import java.security.KeyFactory
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.MessageDigest
import java.security.PrivateKey
import java.security.ProviderException
import java.security.Signature
import java.security.interfaces.ECPublicKey
import java.security.spec.ECGenParameterSpec
import java.util.concurrent.atomic.AtomicBoolean

/**
 * API 29+. Requires USE_BIOMETRIC. Generate and open keys off the UI thread.
 * Only the long-lived, non-exportable device approval key is persisted.
 * No pairing secret, media key, or session payload enters the Keystore.
 */
class SecureIdentity private constructor(
    private val signingKey: PrivateKey,
    private val publicPoint: ByteArray,
    private val chain: List<ByteArray>
) {
    enum class Purpose(val wire: Int, val title: String) {
        START_PRIVATE(1, "Start private streaming"),
        UNLOCK_HOST(2, "Unlock the AetherDeck host"),
        APPROVE_SPECTATOR(3, "Approve a read-only viewer")
    }

    fun publicKeySec1(): ByteArray = publicPoint.copyOf()

    /** Leaf first. The relying party must validate the chain, challenge and key authorizations. */
    fun certificateChain(): List<ByteArray> = chain.map { it.copyOf() }

    /**
     * Supply expectations from local UI state and the authenticated session,
     * separately from the untrusted bytes. Cancel the returned signal on stop.
     * The host enforces a final 30-second limit and consumes every attempt.
     */
    fun approve(
        activity: Activity,
        requestId: Long,
        purpose: Purpose,
        subjectId: Long,
        sessionBinding: ByteArray,
        signingPayload: ByteArray,
        onResult: (Result<ByteArray>) -> Unit
    ): CancellationSignal {
        val payload = signingPayload.copyOf()
        require(payload.size == 117 && sessionBinding.size == 32)
        val header = ByteBuffer.wrap(payload)
        require(header.int == 0x41444101 && header.get().toInt() == purpose.wire)
        require(header.long == requestId && header.long == subjectId)
        require(MessageDigest.isEqual(sessionBinding, payload.copyOfRange(21, 53)))
        val fingerprint = MessageDigest.getInstance("SHA-256").digest(publicPoint)
        require(MessageDigest.isEqual(fingerprint, payload.copyOfRange(53, 85)))

        val signature = Signature.getInstance("SHA256withECDSA")
        signature.initSign(signingKey)
        val signal = CancellationSignal()
        val finished = AtomicBoolean()
        fun fail() {
            if (finished.compareAndSet(false, true)) {
                onResult(Result.failure(SecurityException("Biometric approval denied")))
            }
        }

        val ui = activity.mainExecutor
        val builder = BiometricPrompt.Builder(activity)
            .setTitle(purpose.title)
            .setSubtitle("AetherDeck • " + java.lang.Long.toHexString(subjectId).padStart(16, '0').uppercase())
            .setConfirmationRequired(true)
            .setNegativeButton("Cancel", ui) { _, _ -> fail() }
        if (Build.VERSION.SDK_INT >= 30) {
            builder.setAllowedAuthenticators(BiometricManager.Authenticators.BIOMETRIC_STRONG)
        }
        // Android 10 accepts only strong biometrics for a hardware CryptoObject.
        builder.build().authenticate(
            BiometricPrompt.CryptoObject(signature), signal, ui,
            object : BiometricPrompt.AuthenticationCallback() {
                override fun onAuthenticationError(code: Int, message: CharSequence) = fail()

                override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                    if (!finished.compareAndSet(false, true)) return
                    val signed = try {
                        check(!signal.isCanceled && !activity.isFinishing && !activity.isDestroyed)
                        val authorized = result.cryptoObject?.signature
                        check(authorized === signature)
                        signature.update(payload)
                        Result.success(signature.sign())
                    } catch (failure: Exception) {
                        Result.failure(failure)
                    }
                    onResult(signed)
                }
            }
        )
        return signal
    }

    companion object {
        private const val ALIAS = "dev.aetherdeck.approval.p256.v1"
        private const val PROVIDER = "AndroidKeyStore"

        private fun store() = KeyStore.getInstance(PROVIDER).apply { load(null) }

        /** Never implicitly replace an invalidated key. Enroll from a fresh host challenge. */
        @Synchronized
        fun enroll(context: Context, attestationChallenge: ByteArray): SecureIdentity {
            require(attestationChallenge.size == 32)
            check(!store().containsAlias(ALIAS))
            val nonce = attestationChallenge.copyOf()
            val canUseStrongBox = context.packageManager.hasSystemFeature(
                PackageManager.FEATURE_STRONGBOX_KEYSTORE
            )
            try {
                generate(nonce, canUseStrongBox)
            } catch (failure: ProviderException) {
                // Do not turn unrelated provider failures into a downgrade.
                if (!canUseStrongBox ||
                    (failure !is StrongBoxUnavailableException &&
                        failure.cause !is StrongBoxUnavailableException) ||
                    store().containsAlias(ALIAS)
                ) throw failure
                generate(nonce, false)
            }
            return open()
        }

        @Suppress("DEPRECATION")
        private fun generate(nonce: ByteArray, strongBox: Boolean) {
            val spec = KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_SIGN)
                .setAlgorithmParameterSpec(ECGenParameterSpec("secp256r1"))
                .setDigests(KeyProperties.DIGEST_SHA256)
                .setIsStrongBoxBacked(strongBox)
                .setAttestationChallenge(nonce)
                .setInvalidatedByBiometricEnrollment(true)
                .setUserAuthenticationRequired(true)
            if (Build.VERSION.SDK_INT >= 30) {
                spec.setUserAuthenticationParameters(0, KeyProperties.AUTH_BIOMETRIC_STRONG)
            } else {
                spec.setUserAuthenticationValidityDurationSeconds(-1)
            }
            KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_EC, PROVIDER).apply {
                initialize(spec.build())
                generateKeyPair()
            }
        }

        @Suppress("DEPRECATION")
        fun open(): SecureIdentity {
            val store = store()
            val privateKey = store.getKey(ALIAS, null) as? PrivateKey
                ?: throw SecurityException("No enrolled hardware key")
            val info = KeyFactory.getInstance(KeyProperties.KEY_ALGORITHM_EC, PROVIDER)
                .getKeySpec(privateKey, KeyInfo::class.java)
            val hardware = if (Build.VERSION.SDK_INT >= 31) {
                info.securityLevel == KeyProperties.SECURITY_LEVEL_STRONGBOX ||
                    info.securityLevel == KeyProperties.SECURITY_LEVEL_TRUSTED_ENVIRONMENT
            } else info.isInsideSecureHardware
            check(hardware && info.origin == KeyProperties.ORIGIN_GENERATED && info.keySize == 256)
            check(info.purposes == KeyProperties.PURPOSE_SIGN)
            check(info.isUserAuthenticationRequired && info.isUserAuthenticationRequirementEnforcedBySecureHardware)
            check(info.userAuthenticationValidityDurationSeconds <= 0)
            check(info.isInvalidatedByBiometricEnrollment)
            if (Build.VERSION.SDK_INT >= 30) {
                check(info.userAuthenticationType == KeyProperties.AUTH_BIOMETRIC_STRONG)
            }
            val certs = checkNotNull(store.getCertificateChain(ALIAS))
            check(certs.size >= 2)
            val pub = certs.first().publicKey as ECPublicKey
            check(pub.params.curve.field.fieldSize == 256)
            val point = byteArrayOf(4) + coordinate(pub.w.affineX) + coordinate(pub.w.affineY)
            return SecureIdentity(privateKey, point, certs.map { it.encoded })
        }

        private fun coordinate(value: BigInteger): ByteArray {
            require(value.signum() >= 0 && value.bitLength() <= 256)
            val encoded = value.toByteArray()
            val n = minOf(encoded.size, 32)
            return ByteArray(32).also { encoded.copyInto(it, 32 - n, encoded.size - n) }
        }
    }
}
