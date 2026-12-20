package dev.aetherdeck

import com.google.zxing.BarcodeFormat
import com.google.zxing.EncodeHintType
import com.google.zxing.qrcode.QRCodeWriter

/** Test fixtures are public byte patterns. Images stay in memory. */
fun main() {
    val qr = PairingQr()
    fun scan(input: ByteArray, version: Int): ByteArray? {
        val matrix = QRCodeWriter().encode(
            input.toString(Charsets.ISO_8859_1), BarcodeFormat.QR_CODE, 432, 432,
            mapOf(EncodeHintType.QR_VERSION to version)
        )
        val luma = ByteArray(matrix.width * matrix.height) {
            if (matrix[it % matrix.width, it / matrix.width]) 0 else -1
        }
        return qr.decode(luma, matrix.width, matrix.height)
    }

    val expected = ByteArray(102) { (it * 197).toByte() }
    byteArrayOf(0x41, 0x44, 0x50, 1, 0, -1, -128).copyInto(expected)
    for (version in listOf(6, 10)) {
        check(expected.contentEquals(scan(expected, version)))
    }
    check(scan(expected.copyOf(101), 6) == null)
    check(scan(expected.copyOf(103), 6) == null)
    expected[3] = 2
    check(scan(expected, 6) == null)
    check(qr.decode(ByteArray(128 * 128), 128, 128) == null)
    println("Verified binary QR decoding, framing and rejection cases.")
}
