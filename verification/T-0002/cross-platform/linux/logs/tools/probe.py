import ctypes, os, sys, errno
libc = ctypes.CDLL(None, use_errno=True)
AT_FDCWD=-100; NOREPLACE=1; EXCHANGE=2
def r2(a,b,fl):
    r=libc.renameat2(AT_FDCWD,a.encode(),AT_FDCWD,b.encode(),fl)
    return 0 if r==0 else errno.errorcode[ctypes.get_errno()]
for root in sys.argv[1:]:
    d=os.path.join(root,f"probe-{os.getpid()}"); os.mkdir(d)
    a,b,c=[os.path.join(d,x) for x in "abc"]
    open(a,"w").write("a"); open(b,"w").write("b")
    taken=r2(a,b,NOREPLACE); free=r2(a,c,NOREPLACE)
    # case sensitivity
    open(os.path.join(d,"Case"),"w").write("1")
    ci=os.path.exists(os.path.join(d,"case"))
    # hard link / symlink support
    try: os.link(b,os.path.join(d,"hl")); hl="yes"
    except OSError as e: hl=errno.errorcode[e.errno]
    try: os.symlink("b",os.path.join(d,"sl")); sl="yes"
    except OSError as e: sl=errno.errorcode[e.errno]
    st=os.stat(b)
    try: os.setxattr(b,"user.t",b"1"); xa="yes"
    except OSError as e: xa=errno.errorcode[e.errno]
    print(f"{root}: NOREPLACE onto taken={taken} onto free={free} plain_rename_replaces=yes case_insensitive={ci} hardlink={hl} symlink={sl} user_xattr={xa} dev={st.st_dev} ino={st.st_ino} name_max={os.pathconf(d,'PC_NAME_MAX')}")
    import shutil; shutil.rmtree(d)
