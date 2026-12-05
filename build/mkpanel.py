#!/usr/bin/env python3
"""Turn the lmdpdg-generated AA545 P_3 A0005 driver into the waffle panel driver.

Keeps the vendor init sequence byte for byte, except the vendor PPS write
(manufacturer register 0x81 on page 0x07), which is rebuilt at runtime from
the drm_dsc_config msm computed, so panel decoder and DPU encoder agree.
"""
import re
import sys

src, dst = sys.argv[1], sys.argv[2]
s = open(src).read()


def sub1(pat, rep, flags=0):
    global s
    s, n = re.subn(pat, rep, s, count=1, flags=flags)
    if n != 1:
        raise SystemExit("substitution failed: " + pat)


P = "panel_aa545_p_3_a0005_dsc"

# --- header / struct ---
sub1(r"// Copyright \(c\) 2026 FIXME\n", "// OnePlus 12 (waffle) panel behind Pixelworks Iris 7 in analog bypass.\n")
sub1(r"#include <linux/module.h>\n", "#include <linux/module.h>\n#include <linux/regulator/consumer.h>\n")
sub1(r"\tstruct gpio_desc \*reset_gpio;\n};",
     "\tstruct gpio_desc *reset_gpio;\n\tstruct gpio_desc *vout_gpio;\n};\n\n"
     "/* vendor order: vddio (+20 ms), vdd, vci */\n"
     "static const struct regulator_bulk_data " + P + "_supplies[] = {\n"
     "\t{ .supply = \"vddio\" },\n\t{ .supply = \"vdd\" },\n\t{ .supply = \"vci\" },\n};")
sub1(r"\tstruct gpio_desc \*vout_gpio;\n", "\tstruct gpio_desc *vout_gpio;\n\tstruct regulator_bulk_data *supplies;\n")

# --- PPS through vendor register 0x81 (5 zero bytes + PPS bytes 0..93) ---
pps_fn = (
    "static void " + P + "_send_pps(struct " + P + " *ctx,\n"
    "\t\t\t\tstruct mipi_dsi_multi_context *dsi_ctx)\n{\n"
    "\tstruct drm_dsc_picture_parameter_set pps;\n"
    "\tu8 buf[1 + 5 + 94] = { 0x81 };\n\n"
    "\tdrm_dsc_pps_payload_pack(&pps, &ctx->dsc);\n"
    "\tmemcpy(&buf[6], &pps, 94);\n"
    "\tmipi_dsi_dcs_write_buffer_multi(dsi_ctx, buf, sizeof(buf));\n}\n\n"
)
sub1(r"(static int " + P + r"_on\()", pps_fn + r"\1")
sub1(r"\tmipi_dsi_dcs_write_seq_multi\(&dsi_ctx, 0x81,\s*0x00, 0x00, 0x00, 0x00, 0x00, 0x11,.*?\);\n",
     "\t" + P + "_send_pps(ctx, &dsi_ctx);\n", re.S)

# --- prepare: power, reset, init; no standard PPS / compression-mode commands ---
sub1(r"\tstruct drm_dsc_picture_parameter_set pps;\n\tint ret;\n\n\t" + P + r"_reset\(ctx\);\n",
     "\tint ret;\n\n"
     "\tret = regulator_enable(ctx->supplies[0].consumer);\n\tif (ret)\n\t\treturn ret;\n\tmsleep(20);\n"
     "\tret = regulator_enable(ctx->supplies[1].consumer);\n\tif (ret)\n\t\tgoto err_vddio;\n"
     "\tret = regulator_enable(ctx->supplies[2].consumer);\n\tif (ret)\n\t\tgoto err_vdd;\n"
     "\tgpiod_set_value_cansleep(ctx->vout_gpio, 1);\n\n"
     "\t" + P + "_reset(ctx);\n")
sub1(r"\t\tgpiod_set_value_cansleep\(ctx->reset_gpio, 1\);\n\t\treturn ret;\n\t}\n\n\tdrm_dsc_pps_payload_pack.*?msleep\(28\);[^\n]*\n\n\treturn 0;\n}",
     "\t\tgpiod_set_value_cansleep(ctx->reset_gpio, 1);\n\t\tgoto err_vci;\n\t}\n\n\treturn 0;\n\n"
     "err_vci:\n\tregulator_disable(ctx->supplies[2].consumer);\n"
     "err_vdd:\n\tregulator_disable(ctx->supplies[1].consumer);\n"
     "err_vddio:\n\tregulator_disable(ctx->supplies[0].consumer);\n\treturn ret;\n}", re.S)
sub1(r"(\tgpiod_set_value_cansleep\(ctx->reset_gpio, 1\);\n)(\n\treturn 0;\n}\n\nstatic const struct drm_display_mode)",
     r"\1\tregulator_bulk_disable(ARRAY_SIZE(" + P + r"_supplies), ctx->supplies);\n\2")

# --- 120 Hz: the generator used the wqhd_sdc_60 timing; wqhd_sdc_120 differs
# only in this rate block of the on-sequence (same porches and DSI clock) ---
W = "\tmipi_dsi_dcs_write_seq_multi(&dsi_ctx, "
sub1(re.escape(W + "0x60, 0x01);"), W + "0x60, 0x02);")
sub1(re.escape(W + "0xb0,\n\t\t\t\t     0x01, 0x00, 0x80, 0x00, 0x00, 0x10);"),
     W + "0xb0,\n\t\t\t\t     0x00, 0x00, 0x80, 0x00, 0x00, 0x10);")
sub1(re.escape(W + "0xb6, 0x00);\n" + W + "0xb8, 0x00);"), W + "0xb6, 0x00);\n" + W + "0xb8, 0x03);")
sub1(re.escape(W + "0x80, 0x40);\n" + W + "0x84, 0x01);"), W + "0x80, 0x40);\n" + W + "0x85, 0x00);")
sub1(re.escape(W + "0x96, 0x0d);\n" + W + "0x98, 0x00);\n" + W + "0x99, 0xff);\n"
               + W + "0x9a, 0xff);\n" + W + "0x9b, 0xff);\n"), W + "0x96, 0x0d);\n")
sub1(r"\* 60 / 1000,", "* 120 / 1000,")

# --- mode / backlight ---
sub1(r"\.brightness = 4094,\n\t\t\.max_brightness = 4094,", ".brightness = 1433,\n\t\t.max_brightness = 3332,")

# --- probe ---
probe_get = (
     "\tret = devm_regulator_bulk_get_const(dev, ARRAY_SIZE(" + P + "_supplies),\n"
     "\t\t\t\t\t    " + P + "_supplies, &ctx->supplies);\n"
     "\tif (ret)\n\t\treturn dev_err_probe(dev, ret, \"Failed to get regulators\\n\");\n\n"
     "\t/* vendor \"panel-vout\" enable line; the bootloader leaves it high */\n"
     "\tctx->vout_gpio = devm_gpiod_get_optional(dev, \"vout\", GPIOD_OUT_HIGH);\n"
     "\tif (IS_ERR(ctx->vout_gpio))\n"
     "\t\treturn dev_err_probe(dev, PTR_ERR(ctx->vout_gpio), \"Failed to get vout-gpios\\n\");\n\n")
sub1(r"(\tctx->reset_gpio = devm_gpiod_get\(dev, \"reset\", GPIOD_OUT_HIGH\);)",
     lambda m: probe_get + m.group(1))
sub1(r"dsi->mode_flags = MIPI_DSI_MODE_VIDEO_BURST \|\n\t\t\t  MIPI_DSI_MODE_NO_EOT_PACKET \|\n\t\t\t  MIPI_DSI_CLOCK_NON_CONTINUOUS;",
     "/* command mode; both DSC slices of a line go in one packet */\n"
     "\tdsi->mode_flags = MIPI_DSI_MODE_NO_EOT_PACKET |\n"
     "\t\t\t  MIPI_DSI_CLOCK_NON_CONTINUOUS |\n"
     "\t\t\t  MIPI_DSI_MODE_DSC_ALL_SLICES_IN_PKT;")
sub1(r"\t/\* TODO: Pass slice_per_pkt = 2 \*/\n", "")
sub1(r'\{ \.compatible = "panel,aa545-p-3-a0005-dsc" \}, // FIXME', '{ .compatible = "oneplus,waffle-aa545-p3-panel" },')
sub1(r'\.name = "panel-panel-aa545-p-3-a0005-dsc"', '.name = "panel-oneplus-waffle"')
sub1(r'MODULE_AUTHOR\("linux-mdss-dsi-panel-driver-generator <fix@me>"\); // FIXME\n', "")
sub1(r'MODULE_DESCRIPTION\("DRM driver for AA545 P 3 A0005 dsc cmd mode panel"\)',
     'MODULE_DESCRIPTION("DRM driver for the OnePlus 12 AA545 P_3 A0005 DSC command mode panel")')

assert "FIXME" not in s.replace("(FIXME)", ""), "leftover FIXME"
assert "0x81,\n\t\t\t\t     0x00, 0x00, 0x00, 0x00, 0x00, 0x11" not in s
open(dst, "w").write(s)
print("wrote", dst)
