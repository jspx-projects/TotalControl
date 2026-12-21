// FUN_1400095e0
// entry 1400095e0
// body [[1400095e0, 140009caf]]
// signature undefined FUN_1400095e0(void)


undefined4 FUN_1400095e0(longlong *param_1,undefined4 param_2,undefined8 param_3,int param_4)

{
  undefined8 *puVar1;
  int iVar2;
  undefined8 uVar3;
  longlong *plVar4;
  
  if (((int)param_1[1] != 0) && (*(int *)((longlong)param_1 + 0x14) == 0)) {
    *(int *)((longlong)param_1 + 0x94) = param_4;
    return (int)param_1[1];
  }
  puVar1 = (undefined8 *)param_1[0x13];
  if (puVar1 != (undefined8 *)0x0) {
    param_1[0x13] = 0;
    (**(code **)*puVar1)(puVar1,1);
  }
  switch((int)param_1[0x12]) {
  case 1:
  case 2:
    goto switchD_140009664_caseD_1;
  case 3:
    plVar4 = (longlong *)FUN_140145810(0x1318);
    FUN_140167c00(plVar4,0,0x1318);
    *(undefined4 *)(plVar4 + 0x202) = 0;
    plVar4[0x20f] = 0;
    *(undefined1 *)((longlong)plVar4 + 0x1014) = 0;
    *(undefined8 *)((longlong)plVar4 + 0x11f4) = 1;
    *(undefined4 *)((longlong)plVar4 + 0x11fc) = 0;
    plVar4[0x210] = 0;
    plVar4[1] = 0;
    *(undefined4 *)(plVar4 + 0x211) = 0;
    *(undefined1 *)((longlong)plVar4 + 0x108c) = 0;
    *(undefined1 *)(plVar4 + 0x232) = 0;
    *plVar4 = (longlong)CCardIOUC::vftable;
    *(undefined4 *)((longlong)plVar4 + 0x120c) = 0;
    break;
  case 4:
    if (param_4 == 0) {
      plVar4 = (longlong *)FUN_140145810(0x1808);
      FUN_140167c00(plVar4,0,0x1808);
      *(undefined4 *)(plVar4 + 0x202) = 0;
      plVar4[0x20f] = 0;
      *(undefined1 *)((longlong)plVar4 + 0x1014) = 0;
      *(undefined8 *)((longlong)plVar4 + 0x11f4) = 1;
      *(undefined4 *)((longlong)plVar4 + 0x11fc) = 0;
      plVar4[0x210] = 0;
      plVar4[1] = 0;
      *(undefined4 *)(plVar4 + 0x211) = 0;
      *(undefined1 *)((longlong)plVar4 + 0x108c) = 0;
      *(undefined1 *)(plVar4 + 0x232) = 0;
      *plVar4 = (longlong)CCardIOUX::vftable;
      break;
    }
    goto switchD_140009664_caseD_1;
  case 5:
  case 0x1b:
    plVar4 = (longlong *)FUN_140145810(0x1348);
    FUN_140167c00(plVar4,0,0x1348);
    *(undefined4 *)(plVar4 + 0x202) = 0;
    plVar4[0x20f] = 0;
    *(undefined1 *)((longlong)plVar4 + 0x1014) = 0;
    *(undefined8 *)((longlong)plVar4 + 0x11f4) = 1;
    *(undefined4 *)((longlong)plVar4 + 0x11fc) = 0;
    plVar4[0x210] = 0;
    plVar4[1] = 0;
    *(undefined4 *)(plVar4 + 0x211) = 0;
    *(undefined1 *)((longlong)plVar4 + 0x108c) = 0;
    *(undefined1 *)(plVar4 + 0x232) = 0;
    *plVar4 = (longlong)CCardIOBF::vftable;
    *(undefined4 *)((longlong)plVar4 + 0x120c) = 0;
    plVar4[0x245] = 0;
    *(undefined4 *)(plVar4 + 0x246) = 0;
    plVar4[0x249] = 0;
    plVar4[0x24a] = 0;
    plVar4[0x248] = 0;
    plVar4[0x247] = 0;
    break;
  case 6:
    if (param_4 == 0) goto switchD_140009664_caseD_24;
    goto switchD_140009664_caseD_1;
  case 7:
    goto switchD_140009664_caseD_7;
  case 8:
    if (param_4 != 0) goto switchD_140009664_caseD_9;
    goto switchD_140009664_caseD_7;
  case 9:
  case 0x1d:
  case 0x1e:
  case 0x1f:
  case 0x20:
  case 0x21:
  case 0x22:
  case 0x23:
  case 0x26:
  case 0x27:
  case 0x28:
  case 0x29:
  case 0x2c:
    goto switchD_140009664_caseD_9;
  case 10:
    if (param_4 == 0) {
      plVar4 = (longlong *)FUN_140145810(0x1810);
      FUN_140167c00(plVar4,0,0x1810);
      *(undefined4 *)(plVar4 + 0x202) = 0;
      plVar4[0x20f] = 0;
      *(undefined1 *)((longlong)plVar4 + 0x1014) = 0;
      *(undefined8 *)((longlong)plVar4 + 0x11f4) = 1;
      *(undefined4 *)((longlong)plVar4 + 0x11fc) = 0;
      plVar4[0x210] = 0;
      plVar4[1] = 0;
      *(undefined4 *)(plVar4 + 0x211) = 0;
      *(undefined1 *)((longlong)plVar4 + 0x108c) = 0;
      *(undefined1 *)(plVar4 + 0x232) = 0;
      *plVar4 = (longlong)CCardIOFF802::vftable;
      break;
    }
switchD_140009664_caseD_1:
    uVar3 = FUN_140145810(0x3300);
    FUN_140167c00(uVar3,0,0x3300);
    plVar4 = (longlong *)FUN_140102910(uVar3);
    break;
  case 0xb:
  case 0xc:
  case 0xd:
  case 0xe:
  case 0xf:
  case 0x10:
  case 0x11:
  case 0x12:
  case 0x13:
  case 0x14:
  case 0x15:
  case 0x16:
  case 0x17:
  case 0x18:
  case 0x19:
  case 0x1a:
    plVar4 = (longlong *)FUN_140145810(0x1da0);
    FUN_140167c00(plVar4,0,0x1da0);
    *(undefined4 *)(plVar4 + 0x202) = 0;
    plVar4[0x20f] = 0;
    *(undefined1 *)((longlong)plVar4 + 0x1014) = 0;
    *(undefined8 *)((longlong)plVar4 + 0x11f4) = 1;
    *(undefined4 *)((longlong)plVar4 + 0x11fc) = 0;
    *(undefined4 *)(plVar4 + 0x211) = 0;
    *(undefined1 *)((longlong)plVar4 + 0x108c) = 0;
    *(undefined1 *)(plVar4 + 0x232) = 0;
    *plVar4 = (longlong)CCardIOHDSP::vftable;
    plVar4[0x210] = 0;
    plVar4[1] = 0;
    *(undefined4 *)(plVar4 + 0x3b3) = 1;
    *(undefined2 *)((longlong)plVar4 + 0x1d9c) = 0xb4;
    FUN_140167c00(plVar4 + 0x261,0,0xa90);
    FUN_140167c00(plVar4 + 0x240,0,0x104);
    *(undefined4 *)((longlong)plVar4 + 0x1304) = 0;
    break;
  case 0x1c:
    if (param_4 == 0) {
      uVar3 = FUN_140145810(0x1928);
      FUN_140167c00(uVar3,0,0x1928);
      plVar4 = (longlong *)FUN_140112900(uVar3);
      break;
    }
    goto switchD_140009664_caseD_9;
  case 0x24:
  case 0x25:
  case 0x2b:
switchD_140009664_caseD_24:
    plVar4 = (longlong *)FUN_140145810(0x1810);
    FUN_140167c00(plVar4,0,0x1810);
    *(undefined4 *)(plVar4 + 0x202) = 0;
    plVar4[0x20f] = 0;
    *(undefined1 *)((longlong)plVar4 + 0x1014) = 0;
    *(undefined8 *)((longlong)plVar4 + 0x11f4) = 1;
    *(undefined4 *)((longlong)plVar4 + 0x11fc) = 0;
    plVar4[0x210] = 0;
    plVar4[1] = 0;
    *(undefined4 *)(plVar4 + 0x211) = 0;
    *(undefined1 *)((longlong)plVar4 + 0x108c) = 0;
    *(undefined1 *)(plVar4 + 0x232) = 0;
    *plVar4 = (longlong)CCardIOUCX::vftable;
    break;
  case 0x2a:
    plVar4 = (longlong *)FUN_140145810(0x1510);
    FUN_140167c00(plVar4,0,0x1510);
    *(undefined4 *)(plVar4 + 0x202) = 0;
    plVar4[0x20f] = 0;
    *(undefined1 *)((longlong)plVar4 + 0x1014) = 0;
    *(undefined8 *)((longlong)plVar4 + 0x11f4) = 1;
    *(undefined4 *)((longlong)plVar4 + 0x11fc) = 0;
    plVar4[0x210] = 0;
    plVar4[1] = 0;
    *(undefined4 *)(plVar4 + 0x211) = 0;
    *(undefined1 *)((longlong)plVar4 + 0x108c) = 0;
    *(undefined1 *)(plVar4 + 0x232) = 0;
    *plVar4 = (longlong)CCardIOHDSPAoX::vftable;
    FUN_140167c00(plVar4 + 0x240,0,0x104);
    *(undefined4 *)(plVar4 + 0x2a1) = 0;
    FUN_140167c00((longlong)plVar4 + 0x1304,0,0x200);
    *(undefined4 *)((longlong)plVar4 + 0x1504) = 0;
    break;
  default:
    plVar4 = (longlong *)FUN_140145810(0x1200);
    FUN_140167c00(plVar4,0,0x1200);
    *(undefined4 *)(plVar4 + 0x202) = 0;
    *plVar4 = (longlong)CCardIO::vftable;
    plVar4[0x20f] = 0;
    *(undefined1 *)((longlong)plVar4 + 0x1014) = 0;
    *(undefined8 *)((longlong)plVar4 + 0x11f4) = 1;
    *(undefined4 *)((longlong)plVar4 + 0x11fc) = 0;
    plVar4[0x210] = 0;
    plVar4[1] = 0;
    *(undefined4 *)(plVar4 + 0x211) = 0;
    *(undefined1 *)((longlong)plVar4 + 0x108c) = 0;
    *(undefined1 *)(plVar4 + 0x232) = 0;
  }
LAB_140009bba:
  iVar2 = (int)param_1[0x12];
  *(undefined4 *)((longlong)param_1 + 0xf7b24) = 0xffffffff;
  *(int *)(param_1 + 0x1ef65) = param_4;
  if ((iVar2 == 1) || (iVar2 == 2)) {
    *(undefined4 *)(param_1 + 0x1ef65) = 1;
  }
  iVar2 = (**(code **)(*plVar4 + 0x18))(plVar4,param_2,iVar2,(longlong)param_1 + 0x2c);
  param_1[0x13] = (longlong)plVar4;
  *(int *)(param_1 + 1) = iVar2;
  if (iVar2 != 0) {
    *(undefined4 *)(param_1 + 0x61c3) = 0xffffff9c;
    *(undefined4 *)((longlong)param_1 + 0x14) = 0;
    *(undefined4 *)((longlong)param_1 + 0xf7b1c) = 0;
  }
  (**(code **)(*param_1 + 8))(param_1);
  if ((int)param_1[0x7bad] != 0) {
    FUN_14001a080(param_1,9,0);
    Sleep(100);
    FUN_14001a080(param_1,9,1);
  }
  iVar2 = FUN_1400596e0(param_1 + 0x1af5b,(int)param_1[0x12],(longlong)param_1 + 0xd53cc);
  *(undefined4 *)((longlong)param_1 + 0x31a4c) = 0;
  *(uint *)(param_1 + 0x1af5a) = (uint)(iVar2 == 0);
  *(undefined2 *)(param_1 + 0x6348) = DAT_1406302d8;
  *(int *)((longlong)param_1 + 0x94) = param_4;
  return (int)param_1[1];
switchD_140009664_caseD_9:
  uVar3 = FUN_140145810(0x2838);
  FUN_140167c00(uVar3,0,0x2838);
  plVar4 = (longlong *)FUN_14010a090(uVar3);
  goto LAB_140009bba;
switchD_140009664_caseD_7:
  uVar3 = FUN_140145810(0x1b48);
  FUN_140167c00(uVar3,0,0x1b48);
  plVar4 = (longlong *)FUN_140108510(uVar3);
  goto LAB_140009bba;
}


