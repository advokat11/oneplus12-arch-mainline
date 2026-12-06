#!/usr/bin/env python3
"""Derive sm8650-oneplus-waffle.dts (OnePlus 12) from sm8650-oneplus-caihong.dts (Pad 2).
Stage 1: simplefb console only; MDSS disabled so the bootloader splash stays alive."""
import re, sys
src, dst = sys.argv[1], sys.argv[2]
s = open(src).read()

def block_span(text, start, brace):
    """brace = index of the node's opening '{'; return (start, end_after_closing_semicolon)."""
    i = brace; depth = 0
    for k in range(i, len(text)):
        if text[k] == "{": depth += 1
        elif text[k] == "}":
            depth -= 1
            if depth == 0:
                e = text.index(";", k) + 1
                if e < len(text) and text[e] == "\n": e += 1
                return start, e
    raise SystemExit("unbalanced at %d" % start)

def drop(text, header_regex, required=True):
    m = re.search(r"(?m)^[ \t]*" + header_regex + r"[^\n]*\{", text)
    if not m:
        if required: raise SystemExit("not found: " + header_regex)
        return text
    a, b = block_span(text, m.start(), m.end() - 1)
    return text[:a] + text[b:]

# board-level nodes that belong to the Pad 2 only
for h in [r"&mdss_dsi0 ", r"&mdss_dsi0_out ", r"&mdss_dsi1_out ", r"&mdss_dsi1 ", r"&mdss_dsi1_phy ",
          r"&mdss_dp0 ", r"&i2c2 ", r"&i2c6 ", r"&spi4 ", r"&i2c_hub_4 ", r"&i2c_hub_7 ",
          r"&\{/sound\} ", r"&swr0 ", r"&lpass_vamacro ",
          r"lcd_vsp_5p5: ", r"lcd_vsn_5p5: ",
          r"ts_reset_active: ", r"ts_reset_suspend: ", r"ts_int_active: ", r"ts_int_suspend: ",
          r"dsi_pw_reset_active: ", r"dsi_pw_reset_suspend: ", r"caihong_tdm_pins: "]:
    s = drop(s, h)
for n in (0, 1, 2, 3, 5, 6):
    s = drop(s, r"&speaker_amp%d " % n)

def sub1(pat, rep):
    global s
    s, n = re.subn(pat, rep, s, count=1)
    if n != 1: raise SystemExit("substitution failed: " + pat)

sub1(r'model = "[^"]*";', 'model = "OnePlus 12";')
sub1(r'"oneplus,pad2"', '"oneplus,waffle"')
# IDs ABL matches against (taken from this phone's stock dtbo table)
sub1(r"oplus,project-id = <[^>]*>;", "oplus,project-id = <22825 22877>;")
sub1(r"oplus,hw-id = <[^>]*>;", "oplus,hw-id = <0x08 0x09 0x10 0x18 0x19 0x20 0x21 0x28>;")
sub1(r'chassis-type = "tablet";', 'chassis-type = "handset";')
# the phone has a modem (the Pad 2 does not); firmware is mdt-split on modem_a
sub1(r'&remoteproc_mpss \{\n\tstatus = "disabled";\n\};',
     '&remoteproc_mpss {\n\tfirmware-name = "qcom/sm8650/modem.mdt", "qcom/sm8650/modem_dtb.mdt";\n\tstatus = "okay";\n};\n\n'
     '/* modem data path: ModemManager wants the IPA net port */\n'
     '&ipa {\n\tfirmware-name = "qcom/sm8650/ipa_fws.mdt";\n\tstatus = "okay";\n};')
# simplefb: bootloader splash, 1440x3168 ARGB8888
sub1(r"width = <3000>;", "width = <1440>;")
sub1(r"height = <2120>;", "height = <3168>;")
sub1(r"stride = <12000>;", "stride = <(1440 * 4)>;")
# Gunyah RM message queue as reported by this phone's firmware
sub1(r"resource-manager-rpc@516ed6657bae360a", "resource-manager-rpc@d4eb34ace45e5607")
sub1(r"reg = <0x516ed665 0x7bae360a 0x516ed665 0x7baec896>;",
     "reg = <0xd4eb34ac 0xe45e5607 0xd4eb34ac 0xe45ee399>;")
# region reserved by waffle firmware but missing from caihong
m = re.search(r"(?m)^\t\tsplash_region \{", s)
if not m:
    raise SystemExit("splash_region not found")
s = (s[:m.start()]
     + "\t\thwfence_shmem: hwfence-shmem@d4e23000 {\n"
       "\t\t\treg = <0x0 0xd4e23000 0x0 0x2dd000>;\n"
       "\t\t\tno-map;\n\t\t};\n\n"
     + s[m.start():])

s += """
/* Panel + Iris rails as the vendor kernel drives them (vddio/px_v18r = L12B
 * 1.8 V, vdd = L11B 1.2 V, vci = L13B 3.2 V). Nothing claims them in stage 1,
 * so keep them on or regulator late cleanup turns the panel off after 30 s. */
&vreg_l11b_1p2 {
\tregulator-boot-on;
\tregulator-always-on;
};

&vreg_l12b_1p8 {
\tregulator-boot-on;
\tregulator-always-on;
};

&vreg_l13b_3p0 {
\tregulator-min-microvolt = <3200000>;
\tregulator-max-microvolt = <3200000>;
\tregulator-boot-on;
\tregulator-always-on;
};
"""
s += """
/* Panel AA545 P_3 A0005 (1440x3168 DSC command mode) behind Pixelworks Iris 7.
 * Iris stays in the analog bypass the bootloader set up (its reset/power lines
 * are left alone), so DSI reaches the panel directly. MTP already describes
 * reset 133, TE 86 and the rails; only the panel and the vout line differ. */
&mdss {
\tstatus = "okay";
};

&mdss_dsi0 {
\tpanel@0 {
\t\tcompatible = "oneplus,waffle-aa545-p3-panel";
\t\tvout-gpios = <&tlmm 91 GPIO_ACTIVE_HIGH>;
\t};
};
"""
s += """
/* WCN7850: PCIe endpoint reset/wake as on stock (perst 94, wake 96), and the
 * RF_CLK1 reference clock the chip runs from (stock cnss votes it). */
&pcie0 {
	perst-gpios = <&tlmm 94 GPIO_ACTIVE_LOW>;
	wake-gpios = <&tlmm 96 GPIO_ACTIVE_HIGH>;
	pinctrl-0 = <&pcie0_default_state>;
	pinctrl-names = "default";
};

&{/wcn7850-pmu} {
	clocks = <&rpmhcc RPMH_RF_CLK1>;
};
"""
s += """
/* Touch: Synaptics S3910 (TouchComm v1) on QUP SPI4, as on stock: irq 162,
 * reset 161, 2.8 V avdd enable 108, vdd from L4B 1.8 V. */
&apps_rsc {
	regulators-0 {
		vreg_l4b_1p8: ldo4 {
			regulator-name = "vreg_l4b_1p8";
			regulator-min-microvolt = <1800000>;
			regulator-max-microvolt = <1800000>;
			regulator-initial-mode = <RPMH_REGULATOR_MODE_HPM>;
		};
	};
};

&spi4 {
	status = "okay";

	touchscreen@0 {
		compatible = "syna,s3910";
		reg = <0>;
		spi-max-frequency = <19000000>;
		interrupts-extended = <&tlmm 162 IRQ_TYPE_LEVEL_LOW>;
		reset-gpios = <&tlmm 161 GPIO_ACTIVE_LOW>;
		avdd-gpios = <&tlmm 108 GPIO_ACTIVE_HIGH>;
		vdd-supply = <&vreg_l4b_1p8>;
	};
};
"""
s += """
/* Main camera: Sony LYT-808 on CCI0 master 1, as on stock cam-sensor0: MCLK1
 * (gpio 101) at 19.2 MHz, reset gpio 82, CSIPHY1. Stock rails: vana L6M 1.8 V,
 * vana2 (v_custom1) L3M 2.8 V, vdig L1M 1.1 V, vio L3N 1.8 V. The MTP dts runs
 * L6M at 2.8 V, so it is pinned to the stock 1.8 V here. */
&vreg_l6m_2p8 {
	regulator-min-microvolt = <1800000>;
	regulator-max-microvolt = <1800000>;
};

/* AF VCM supply (stock cam_vaf): L5M at 3.0 V, unused elsewhere */
&vreg_l5m_1p8 {
	regulator-min-microvolt = <3000000>;
	regulator-max-microvolt = <3000000>;
};

&cci0 {
	status = "okay";
};

&cci0_i2c1 {
	camera@1a {
		compatible = "sony,lyt808";
		reg = <0x1a>;
		clocks = <&camcc CAM_CC_MCLK1_CLK>;
		assigned-clocks = <&camcc CAM_CC_MCLK1_CLK>;
		assigned-clock-rates = <19200000>;
		pinctrl-0 = <&cam1_default>;
		pinctrl-names = "default";
		reset-gpios = <&tlmm 82 GPIO_ACTIVE_LOW>;
		vio-supply = <&vreg_l3n_1p8>;
		vana-supply = <&vreg_l6m_2p8>;
		vana2-supply = <&vreg_l3m_2p8>;
		vdig-supply = <&vreg_l1m_1p1>;
		lens-focus = <&lyt808_af>;
		orientation = <1>; /* back */
		rotation = <90>;

		port {
			lyt808_ep: endpoint {
				bus-type = <1>; /* MEDIA_BUS_TYPE_CSI2_CPHY */
				data-lanes = <0 1 2>;
				/* half the symbol rate: IOP PLL 2924.8 MHz / 2 */
				link-frequencies = /bits/ 64 <731200000>;
				remote-endpoint = <&csiphy1_ep>;
			};
		};
	};

	/* AK7316 VCM: same register map as the AK7375 */
	lyt808_af: camera-lens@c {
		compatible = "asahi-kasei,ak7316";
		reg = <0x0c>;
		vdd-supply = <&vreg_l5m_1p8>;
		vio-supply = <&vreg_l3n_1p8>;
	};
};

/* Ultra-wide: Sony IMX581 on CCI0 master 0, as on stock cam-sensor1: MCLK2
 * (gpio 102), reset gpio 14, CSIPHY2, C-PHY 3 trios. Stock rails: vana L4M
 * 2.9 V, v_custom1 L6N 1.8 V, vdig L2M 1.1 V, vio L3N. */
&vreg_l4m_2p8 {
	/* 16 mV steps here: 2.896 V is the closest to stock 2.9 V */
	regulator-min-microvolt = <2896000>;
	regulator-max-microvolt = <2896000>;
};

&vreg_l6n_2p8 {
	regulator-min-microvolt = <1800000>;
	regulator-max-microvolt = <1800000>;
};

&vreg_l2m_1p056 {
	regulator-min-microvolt = <1104000>;
	regulator-max-microvolt = <1104000>;
};

&cci0_i2c0 {
	camera@1a {
		compatible = "sony,imx581";
		reg = <0x1a>;
		clocks = <&camcc CAM_CC_MCLK2_CLK>;
		assigned-clocks = <&camcc CAM_CC_MCLK2_CLK>;
		assigned-clock-rates = <19200000>;
		pinctrl-0 = <&cam2_default>;
		pinctrl-names = "default";
		reset-gpios = <&tlmm 14 GPIO_ACTIVE_LOW>;
		vio-supply = <&vreg_l3n_1p8>;
		vana-supply = <&vreg_l4m_2p8>;
		vana2-supply = <&vreg_l6n_2p8>;
		vdig-supply = <&vreg_l2m_1p056>;
		orientation = <1>; /* back */
		rotation = <90>;

		port {
			imx581_ep: endpoint {
				bus-type = <1>; /* MEDIA_BUS_TYPE_CSI2_CPHY */
				data-lanes = <0 1 2>;
				/* CamX: 1200 Msps per trio */
				link-frequencies = /bits/ 64 <600000000>;
				remote-endpoint = <&csiphy2_ep>;
			};
		};
	};
};

/* Front: Sony IMX615 on QUP I2C9 (not CCI) at 1 MHz, as on stock: MCLK4
 * (gpio 104), reset gpio 7, CSIPHY4, D-PHY 4 lanes. Stock rails: vana L4N
 * 2.8 V, vdig L2N 1.1 V, vio L3N. */
&vreg_l4n_1p8 {
	regulator-min-microvolt = <2800000>;
	regulator-max-microvolt = <2800000>;
};

/* L2N at 1.104 V (as L2M) resets the whole phone the moment it is enabled;
 * 1.096 V is fine. */
&vreg_l2n_1p056 {
	regulator-min-microvolt = <1096000>;
	regulator-max-microvolt = <1096000>;
};

/* Sensor vdig rails: MTP lets consumers set the load, and with none declared
 * the LDO may sit in LPM while a sensor pulls hundreds of mA (stock votes
 * 1.2 A). Keep the camera vdig rails in HPM. */
&vreg_l1m_1p1 {
	/delete-property/ regulator-allow-set-load;
	regulator-allowed-modes = <RPMH_REGULATOR_MODE_HPM>;
};

&vreg_l2m_1p056 {
	/delete-property/ regulator-allow-set-load;
	regulator-allowed-modes = <RPMH_REGULATOR_MODE_HPM>;
};

&vreg_l1n_1p1 {
	/delete-property/ regulator-allow-set-load;
	regulator-allowed-modes = <RPMH_REGULATOR_MODE_HPM>;
};

&vreg_l2n_1p056 {
	/delete-property/ regulator-allow-set-load;
	regulator-allowed-modes = <RPMH_REGULATOR_MODE_HPM>;
};

&gpi_dma2 {
	status = "okay";
};

&qupv3_id_1 {
	status = "okay";
};

&i2c9 {
	clock-frequency = <1000000>;
	status = "okay";

	camera@10 {
		compatible = "sony,imx615";
		reg = <0x10>;
		/* stock cam_clk-supply: CCI sensors get it through the CCI */
		power-domains = <&camcc CAM_CC_TITAN_TOP_GDSC>;
		clocks = <&camcc CAM_CC_MCLK4_CLK>;
		assigned-clocks = <&camcc CAM_CC_MCLK4_CLK>;
		assigned-clock-rates = <19200000>;
		pinctrl-0 = <&cam4_default>;
		pinctrl-names = "default";
		reset-gpios = <&tlmm 7 GPIO_ACTIVE_LOW>;
		vio-supply = <&vreg_l3n_1p8>;
		vana-supply = <&vreg_l4n_1p8>;
		vdig-supply = <&vreg_l2n_1p056>;
		orientation = <0>; /* front */
		rotation = <270>;

		port {
			imx615_ep: endpoint {
				data-lanes = <1 2 3 4>;
				/* CamX: 889.6 Mbps per lane */
				link-frequencies = /bits/ 64 <444800000>;
				remote-endpoint = <&csiphy4_ep>;
			};
		};
	};
};

/* Tele: OmniVision OV64B40 on CCI1 master 0, as on stock cam-sensor2: MCLK3
 * (gpio 103), reset gpio 109, CSIPHY0, C-PHY 3 trios. Stock rails: vana L4N
 * 2.8 V, vdig L1N 1.1 V, vio L3N, v_custom1 L5N 2.8 V (vaf L7N is for the
 * focus motor and OIS, not used yet). */
&vreg_l1n_1p1 {
	/* 1.096 V like L2N: 1.104 V on L2N resets the phone */
	regulator-min-microvolt = <1096000>;
	regulator-max-microvolt = <1096000>;
};

&cci1 {
	status = "okay";
};

&cci1_i2c0 {
	camera@10 {
		compatible = "ovti,ov64b40";
		reg = <0x10>;
		clocks = <&camcc CAM_CC_MCLK3_CLK>;
		assigned-clocks = <&camcc CAM_CC_MCLK3_CLK>;
		assigned-clock-rates = <19200000>;
		pinctrl-0 = <&cam3_default>;
		pinctrl-names = "default";
		reset-gpios = <&tlmm 109 GPIO_ACTIVE_LOW>;
		vio-supply = <&vreg_l3n_1p8>;
		vana-supply = <&vreg_l4n_1p8>;
		vana2-supply = <&vreg_l5n_2p8>;
		vdig-supply = <&vreg_l1n_1p1>;
		orientation = <1>; /* back */
		rotation = <90>;

		port {
			ov64b40_ep: endpoint {
				bus-type = <1>; /* MEDIA_BUS_TYPE_CSI2_CPHY */
				data-lanes = <0 1 2>;
				/* CamX: 1589.6 Msps per trio */
				link-frequencies = /bits/ 64 <794800000>;
				remote-endpoint = <&csiphy0_ep>;
			};
		};
	};
};

/* CSIPHY rails as on stock: L2I 0.88 V, L3I 1.2 V */
&camss {
	vdd-csiphy01-0p9-supply = <&vreg_l2i_0p88>;
	vdd-csiphy01-1p2-supply = <&vreg_l3i_1p2>;
	vdd-csiphy24-0p9-supply = <&vreg_l2i_0p88>;
	vdd-csiphy24-1p2-supply = <&vreg_l3i_1p2>;
	status = "okay";

	ports {
		port@0 {
			csiphy0_ep: endpoint {
				bus-type = <1>; /* MEDIA_BUS_TYPE_CSI2_CPHY */
				data-lanes = <0 1 2>;
				remote-endpoint = <&ov64b40_ep>;
			};
		};

		port@1 {
			csiphy1_ep: endpoint {
				bus-type = <1>; /* MEDIA_BUS_TYPE_CSI2_CPHY */
				data-lanes = <0 1 2>;
				remote-endpoint = <&lyt808_ep>;
			};
		};

		port@2 {
			csiphy2_ep: endpoint {
				bus-type = <1>; /* MEDIA_BUS_TYPE_CSI2_CPHY */
				data-lanes = <0 1 2>;
				remote-endpoint = <&imx581_ep>;
			};
		};

		port@4 {
			csiphy4_ep: endpoint {
				data-lanes = <0 1 2 3>;
				remote-endpoint = <&imx615_ep>;
			};
		};
	};
};
"""
open(dst, "w").write(s)
print("wrote", dst)
