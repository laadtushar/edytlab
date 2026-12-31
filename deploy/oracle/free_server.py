#!/usr/bin/env python3
"""Create the edytlab test server on Oracle Cloud's Always Free tier, and
nothing that could cost money.

Plan only by default: reads the account, adds what it would create to what
already exists, and prints the totals against the Always Free limits. It
refuses (exit 2) if any total would go over, if the shape is not the free
Arm shape, or if the account has anything it cannot count. --create does
the same checks again and then creates: one VCN, one public subnet, an
internet gateway, a route table, a security list (22, 80, 443/tcp,
443/udp), and one VM.Standard.A1.Flex instance (2 OCPU, 12 GB, or with
--ocpus 1 the half-size 1 OCPU, 6 GB; 150 GB boot volume, Ubuntu 24.04 aarch64, one ephemeral public IPv4). No block
volumes, no backups, no reserved IPs, no load balancer.

Out of host capacity (common in Mumbai): --create --retry-minutes N tries
again every N minutes, up to --retry-hours, with the same free shape only.

Needs: pip install oci; ~/.oci/config (API key); --ssh-key FILE (public).
The account's IDs stay in ~/.oci/config, never in this repository.
"""
import argparse, sys, time
import oci

SHAPE = "VM.Standard.A1.Flex"
BOOT_GB = 150
# The two sizes this script may ask for: the whole free A1 allowance, or half
# of it when Mumbai has no room for the whole (--ocpus 1). Both stay inside
# FREE below; plan() still adds them to what exists and refuses past it.
SIZES = {2: 12, 1: 6}
OCPUS, MEM_GB = 2, SIZES[2]
# Always Free limits (docs.oracle.com/en-us/iaas/Content/FreeTier/resourceref.htm,
# checked 2026-12-22). Free Tier tenancies: 2 OCPU / 12 GB A1, 200 GB block
# storage incl. boot volumes, 5 volume backups, 2 VCNs.
FREE = {"a1_ocpus": 2, "a1_mem_gb": 12, "storage_gb": 200, "backups": 5, "vcns": 2,
        "micro_vms": 2}
NAME = "edytlab"

def L(fn, *a, **k):
    return oci.pagination.list_call_get_all_results(fn, *a, **k).data

def live(xs):
    return [x for x in xs if x.lifecycle_state not in ("TERMINATED", "TERMINATING")]

def usage(cfg):
    t = cfg["tenancy"]
    idn = oci.identity.IdentityClient(cfg)
    home = [r.region_name for r in idn.list_region_subscriptions(t).data if r.is_home_region]
    if home != [cfg["region"]]:
        sys.exit(f"refuse: Always Free compute runs only in the home region {home}, config says {cfg['region']}")
    comps = [t] + [c.id for c in L(idn.list_compartments, t, compartment_id_in_subtree=True)
                   if c.lifecycle_state == "ACTIVE"]
    ads = [a.name for a in idn.list_availability_domains(t).data]
    cc, bs, vn = (oci.core.ComputeClient(cfg), oci.core.BlockstorageClient(cfg),
                  oci.core.VirtualNetworkClient(cfg))
    u = dict.fromkeys(FREE, 0); unknown = []
    for c in comps:
        for i in live(L(cc.list_instances, c)):
            if i.shape == SHAPE:
                u["a1_ocpus"] += i.shape_config.ocpus; u["a1_mem_gb"] += i.shape_config.memory_in_gbs
            elif i.shape == "VM.Standard.E2.1.Micro":
                u["micro_vms"] += 1
            else:
                unknown.append(f"instance {i.display_name} ({i.shape}) is not an Always Free shape")
        for ad in ads:
            u["storage_gb"] += sum(b.size_in_gbs for b in live(L(bs.list_boot_volumes, availability_domain=ad, compartment_id=c)))
        u["storage_gb"] += sum(v.size_in_gbs for v in live(L(bs.list_volumes, compartment_id=c)))
        u["backups"] += len(live(L(bs.list_volume_backups, compartment_id=c))) + \
                        len(live(L(bs.list_boot_volume_backups, compartment_id=c)))
        u["vcns"] += len(live(L(vn.list_vcns, compartment_id=c)))
        if live(L(vn.list_public_ips, scope="REGION", compartment_id=c, lifetime="RESERVED")):
            unknown.append("a reserved public IP exists; this script never makes one")
    return u, unknown, comps[0], ads

def plan(cfg, new_vcn=True):
    u, unknown, comp, ads = usage(cfg)
    add = {"a1_ocpus": OCPUS, "a1_mem_gb": MEM_GB, "storage_gb": BOOT_GB, "vcns": 1 if new_vcn else 0}
    bad = list(unknown)
    print(f"{'resource':12} {'now':>6} {'+new':>6} {'total':>6} {'free limit':>10}")
    for k, lim in FREE.items():
        tot = u[k] + add.get(k, 0)
        print(f"{k:12} {u[k]:>6g} {add.get(k,0):>6g} {tot:>6g} {lim:>10g}")
        if tot > lim: bad.append(f"{k}: {tot} > {lim}")
    if bad:
        print("REFUSE:\n  " + "\n  ".join(bad)); sys.exit(2)
    print("within Always Free limits")
    return comp, ads

def create(cfg, ssh_key, comp, ad):
    vn, cc = oci.core.VirtualNetworkClient(cfg), oci.core.ComputeClient(cfg)
    m = oci.core.models
    wait = lambda c, r, s: oci.wait_until(c, r, "lifecycle_state", s, max_wait_seconds=600).data
    # Rerun-safe: reuse the network an earlier run made, so a restart after a
    # capacity wait never builds a second one.
    old = [v for v in live(L(vn.list_vcns, compartment_id=comp)) if v.display_name == NAME]
    if old:
        vcn = old[0]
        sub = [x for x in live(L(vn.list_subnets, compartment_id=comp, vcn_id=vcn.id)) if x.display_name == NAME]
        if not sub: sys.exit("refuse: VCN edytlab exists without its subnet; fix by hand")
        return cc_launch(cfg, ssh_key, comp, ad, sub[0])
    vcn = wait(vn, vn.get_vcn(vn.create_vcn(m.CreateVcnDetails(compartment_id=comp, cidr_blocks=["10.0.0.0/16"], display_name=NAME, dns_label=NAME)).data.id), "AVAILABLE")
    igw = wait(vn, vn.get_internet_gateway(vn.create_internet_gateway(m.CreateInternetGatewayDetails(compartment_id=comp, vcn_id=vcn.id, is_enabled=True, display_name=NAME)).data.id), "AVAILABLE")
    rt = wait(vn, vn.get_route_table(vn.create_route_table(m.CreateRouteTableDetails(compartment_id=comp, vcn_id=vcn.id, display_name=NAME, route_rules=[m.RouteRule(destination="0.0.0.0/0", network_entity_id=igw.id)])).data.id), "AVAILABLE")
    tcp = lambda p: m.IngressSecurityRule(protocol="6", source="0.0.0.0/0", tcp_options=m.TcpOptions(destination_port_range=m.PortRange(min=p, max=p)))
    sl = wait(vn, vn.get_security_list(vn.create_security_list(m.CreateSecurityListDetails(compartment_id=comp, vcn_id=vcn.id, display_name=NAME,
        egress_security_rules=[m.EgressSecurityRule(protocol="all", destination="0.0.0.0/0")],
        ingress_security_rules=[tcp(22), tcp(80), tcp(443), m.IngressSecurityRule(protocol="17", source="0.0.0.0/0", udp_options=m.UdpOptions(destination_port_range=m.PortRange(min=443, max=443)))])).data.id), "AVAILABLE")
    sub = wait(vn, vn.get_subnet(vn.create_subnet(m.CreateSubnetDetails(compartment_id=comp, vcn_id=vcn.id, cidr_block="10.0.0.0/24", display_name=NAME, dns_label="pub", route_table_id=rt.id, security_list_ids=[sl.id])).data.id), "AVAILABLE")
    return cc_launch(cfg, ssh_key, comp, ad, sub)

def cc_launch(cfg, ssh_key, comp, ad, sub):
    cc, m = oci.core.ComputeClient(cfg), oci.core.models
    imgs = cc.list_images(comp, operating_system="Canonical Ubuntu", operating_system_version="24.04", shape=SHAPE, sort_by="TIMECREATED", sort_order="DESC").data
    if not imgs: sys.exit("refuse: no Ubuntu 24.04 aarch64 image for the free shape")
    d = m.LaunchInstanceDetails(compartment_id=comp, availability_domain=ad, display_name=NAME, shape=SHAPE,
        shape_config=m.LaunchInstanceShapeConfigDetails(ocpus=OCPUS, memory_in_gbs=MEM_GB),
        source_details=m.InstanceSourceViaImageDetails(image_id=imgs[0].id, boot_volume_size_in_gbs=BOOT_GB),
        create_vnic_details=m.CreateVnicDetails(subnet_id=sub.id, assign_public_ip=True),
        metadata={"ssh_authorized_keys": ssh_key})
    return cc, d

PUBLIC_KEY_TYPES = {"ssh-ed25519", "ssh-rsa", "ecdsa-sha2-nistp256", "ecdsa-sha2-nistp384",
                    "ecdsa-sha2-nistp521", "sk-ssh-ed25519@openssh.com", "sk-ecdsa-sha2-nistp256@openssh.com"}

def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--create", action="store_true")
    ap.add_argument("--ssh-key")
    ap.add_argument("--retry-minutes", type=int, default=15)
    ap.add_argument("--retry-hours", type=float, default=48)
    ap.add_argument("--ocpus", type=int, choices=sorted(SIZES), default=2,
                    help="2 = 2 OCPU/12 GB (default); 1 = 1 OCPU/6 GB when 2 has no capacity")
    a = ap.parse_args()
    global OCPUS, MEM_GB
    OCPUS, MEM_GB = a.ocpus, SIZES[a.ocpus]
    cfg = oci.config.from_file()
    comp, ads = plan(cfg)
    if not a.create: return
    if not a.ssh_key: sys.exit("refuse: --create needs --ssh-key")
    with open(a.ssh_key) as f:
        key = f.read(16384).strip()
    # Only OpenSSH public key lines may go into the instance's metadata.
    lines = key.splitlines()
    if not lines or not all(l.split(" ", 1)[0] in PUBLIC_KEY_TYPES and len(l.split()) >= 2 for l in lines):
        sys.exit("refuse: --ssh-key must hold only OpenSSH public key lines (ssh-ed25519 ..., ssh-rsa ...)")
    cc, d = create(cfg, key, comp, ads[0])
    end = time.time() + a.retry_hours * 3600
    while True:
        plan(cfg, new_vcn=False)  # the totals again before each try
        mine = [i for i in live(L(cc.list_instances, cfg["tenancy"])) if i.display_name == NAME]
        if mine:
            print("an edytlab instance already exists:", mine[0].lifecycle_state, "- not launching another"); return
        try:
            i = cc.launch_instance(d).data
            print("launched", i.display_name, i.lifecycle_state); return
        except oci.exceptions.ServiceError as e:
            if "capacity" not in str(e.message).lower() or time.time() > end: raise
            print(time.strftime("%H:%M"), "out of free Arm capacity; next try in", a.retry_minutes, "min", flush=True)
            time.sleep(a.retry_minutes * 60)

if __name__ == "__main__":
    main()
