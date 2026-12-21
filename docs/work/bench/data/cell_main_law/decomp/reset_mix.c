// reset_mix
// entry 140016b40
// body [[140016b40, 140018c7e]]
// signature undefined __fastcall reset_mix(longlong model, int family, int selector, int flags, undefined4 unused)


/* WARNING: Function: __security_check_cookie replaced with injection: security_check_cookie */

undefined8 reset_mix(longlong model,int family,int selector,int flags,float unused)

{
  ushort uVar1;
  float fVar2;
  ulonglong uVar3;
  longlong lVar4;
  float *cell;
  uint uVar5;
  int iVar6;
  longlong lVar7;
  ulonglong uVar8;
  TmWireRecord_conflict TVar9;
  longlong lVar10;
  undefined4 in_register_00000084;
  int iVar11;
  ulonglong uVar12;
  uint *puVar13;
  int iVar14;
  uint uVar15;
  int iVar16;
  uint uVar17;
  int iVar18;
  int iVar19;
  longlong lVar20;
  bool bVar21;
  bool bVar22;
  bool bVar23;
  float fVar24;
  float fVar25;
  undefined1 auStackY_d8 [32];
  int local_a8;
  ulonglong local_98;
  TmWireRecord_conflict local_88;
  ulonglong local_80;
  
  uVar3 = CONCAT44(in_register_00000084,selector);
  local_80 = DAT_1401e6040 ^ (ulonglong)auStackY_d8;
  if ((flags == 0) && (DAT_14062c9d8 != 0)) {
    return 0;
  }
  if (family == 5) {
    *(undefined1 *)(model + 0x2a04c) = 0;
  }
  fVar25 = DAT_1401ca708;
  fVar2 = DAT_1401ca654;
  if (selector == 0) goto LAB_140017b97;
  if (selector < 4) {
LAB_140016c01:
    if (selector == 2) {
      uVar5 = 0;
      local_98 = 0x54;
    }
    else {
      if (selector != 8) goto LAB_140016c27;
      uVar5 = 0;
      local_98 = 0x34;
    }
LAB_140016c35:
    uVar12 = (ulonglong)uVar5;
    iVar14 = 0xb;
    local_88 = (TmWireRecord_conflict)((ulonglong)local_88 & 0xffffffff00000000);
    if (0 < *(int *)(model + 90000)) {
      do {
        if (uVar12 <= local_98) {
          iVar16 = (uVar5 - 0xb) + iVar14;
          puVar13 = (uint *)(uVar12 * 0x5c + 0xb8e8 + model);
          lVar7 = (local_98 - uVar12) + 1;
          do {
            cell_value_setter((longlong *)model,
                              (float *)((longlong)iVar16 * 200 + *(longlong *)(model + 0xb870)),
                              (ulonglong)*puVar13,unused,-1,flags);
            iVar16 = iVar16 + 1;
            puVar13 = puVar13 + 0x17;
            lVar7 = lVar7 + -1;
          } while (lVar7 != 0);
        }
        cell_value_setter((longlong *)model,
                          (float *)((longlong)iVar14 * 200 + *(longlong *)(model + 0xb870)),
                          (ulonglong)*(uint *)(model + 0xbcdc),unused,-1,flags);
        cell_value_setter((longlong *)model,
                          (float *)((longlong)(iVar14 + -2) * 200 + *(longlong *)(model + 0xb870)),
                          (ulonglong)*(uint *)(model + 0xbc24),unused,-1,flags);
        cell_value_setter((longlong *)model,
                          (float *)((longlong)(iVar14 + -4) * 200 + *(longlong *)(model + 0xb870)),
                          (ulonglong)*(uint *)(model + 0xbb6c),unused,-1,flags);
        cell_value_setter((longlong *)model,
                          (float *)((longlong)(iVar14 + -3) * 200 + *(longlong *)(model + 0xb870)),
                          (ulonglong)*(uint *)(model + 0xbbc8),unused,-1,flags);
        iVar14 = iVar14 + 0x55;
        iVar16 = local_88._0_4_ + 1;
        local_88._0_4_ = iVar16;
      } while (iVar16 < *(int *)(model + 90000));
    }
    iVar14 = 0xb;
    local_88 = (TmWireRecord_conflict)((ulonglong)local_88 & 0xffffffff00000000);
    if (0 < *(int *)(model + 0x15f94)) {
      do {
        if (uVar12 <= local_98) {
          iVar16 = (uVar5 - 0xb) + iVar14;
          puVar13 = (uint *)(uVar12 * 0x5c + 0xd774 + model);
          lVar7 = (local_98 - uVar12) + 1;
          do {
            cell_value_setter((longlong *)model,
                              (float *)((longlong)iVar16 * 200 + *(longlong *)(model + 0xb878)),
                              (ulonglong)*puVar13,unused,-1,flags);
            iVar16 = iVar16 + 1;
            puVar13 = puVar13 + 0x17;
            lVar7 = lVar7 + -1;
          } while (lVar7 != 0);
        }
        cell_value_setter((longlong *)model,
                          (float *)((longlong)iVar14 * 200 + *(longlong *)(model + 0xb878)),
                          (ulonglong)*(uint *)(model + 0xdb68),unused,-1,flags);
        cell_value_setter((longlong *)model,
                          (float *)((longlong)(iVar14 + -2) * 200 + *(longlong *)(model + 0xb878)),
                          (ulonglong)*(uint *)(model + 0xdab0),unused,-1,flags);
        cell_value_setter((longlong *)model,
                          (float *)((longlong)(iVar14 + -4) * 200 + *(longlong *)(model + 0xb878)),
                          (ulonglong)*(uint *)(model + 0xd9f8),unused,-1,flags);
        cell_value_setter((longlong *)model,
                          (float *)((longlong)(iVar14 + -3) * 200 + *(longlong *)(model + 0xb878)),
                          (ulonglong)*(uint *)(model + 0xda54),unused,-1,flags);
        iVar14 = iVar14 + 0x55;
        iVar16 = local_88._0_4_ + 1;
        local_88._0_4_ = iVar16;
      } while (iVar16 < *(int *)(model + 0x15f94));
    }
    uVar17 = 0;
    if (0 < *(int *)(model + 0x15f98)) {
      local_a8 = 0;
      local_88 = (TmWireRecord_conflict)((ulonglong)local_88 & 0xffffffff00000000);
LAB_140016f60:
      if (uVar12 <= local_98) {
        puVar13 = (uint *)(uVar12 * 0x5c + 0xf600 + model);
        uVar8 = uVar12;
        uVar15 = uVar5;
        do {
          if ((selector != 8) || (uVar8 != 5)) {
            cell_value_setter((longlong *)model,
                              (float *)((longlong)(int)(uVar17 * 0x55 + uVar15) * 200 +
                                       *(longlong *)(model + 0xb880)),(ulonglong)*puVar13,unused,-1,
                              flags);
          }
          uVar15 = uVar15 + 1;
          uVar8 = uVar8 + 1;
          puVar13 = puVar13 + 0x17;
        } while ((longlong)uVar8 <= (longlong)local_98);
      }
      if (selector - 7U < 2) goto switchD_14001703e_caseD_3;
      uVar1 = *(ushort *)(model + 0xf68ec);
      uVar3 = (ulonglong)uVar1;
      bVar21 = false;
      if (0x101 < uVar17) goto switchD_14001703e_caseD_3;
      switch(*(undefined4 *)(model + 0x90)) {
      default:
        goto switchD_14001703e_caseD_3;
      case 4:
        bVar23 = SBORROW4(uVar17,2);
        bVar22 = (int)(uVar17 - 2) < 0;
        goto LAB_1400171f6;
      case 5:
        bVar21 = false;
        break;
      case 6:
        bVar23 = SBORROW4(uVar17,7);
        bVar22 = (int)(uVar17 - 7) < 0;
        goto LAB_1400171f6;
      case 7:
        bVar21 = false;
        if (0x1f < uVar1) {
          bVar21 = true;
        }
        break;
      case 8:
        bVar21 = false;
        if (0x34 < uVar1) {
          bVar21 = true;
        }
        break;
      case 9:
      case 0x1e:
      case 0x21:
      case 0x27:
      case 0x2c:
        bVar21 = false;
        break;
      case 10:
        bVar21 = false;
        if (0x1b < uVar1) {
          bVar21 = true;
        }
        break;
      case 0xb:
        bVar23 = SBORROW4(uVar17,0x1a);
        iVar14 = uVar17 - 0x1a;
        goto LAB_1400171ec;
      case 0xc:
        bVar23 = SBORROW4(uVar17,0x12);
        iVar14 = uVar17 - 0x12;
LAB_1400171ec:
        bVar22 = iVar14 < 0;
        goto LAB_1400171f6;
      case 0x1c:
        goto switchD_14001703e_caseD_1c;
      case 0x1f:
        goto switchD_14001703e_caseD_1f;
      case 0x20:
        bVar21 = false;
        break;
      case 0x22:
        bVar23 = SBORROW4(uVar17,8);
        bVar22 = (int)(uVar17 - 8) < 0;
        goto LAB_1400171f6;
      case 0x23:
        bVar23 = SBORROW4(uVar17,8);
        bVar22 = (int)(uVar17 - 8) < 0;
LAB_1400171f6:
        bVar21 = false;
        if (bVar23 == bVar22) {
          bVar21 = false;
        }
        break;
      case 0x24:
        goto switchD_14001703e_caseD_24;
      case 0x25:
        bVar21 = false;
        if (0x1b < uVar1) {
          bVar21 = true;
        }
        goto switchD_14001703e_caseD_24;
      case 0x26:
        bVar21 = false;
        break;
      case 0x28:
        bVar21 = false;
        if (9 < uVar1) {
          bVar21 = true;
        }
        goto switchD_14001703e_caseD_1f;
      case 0x2b:
        if ((int)uVar17 < 3) {
          bVar21 = true;
          break;
        }
        goto LAB_140017202;
      }
      goto LAB_1400171f9;
    }
LAB_1400173c6:
    if ((selector == 2) || (selector == 8)) {
      uVar5 = *(uint *)(model + 0x90);
      if (((uVar5 - 2 & 0xfffffffa) == 0) && (uVar5 != 7)) {
        lVar20 = 0;
        lVar7 = 4;
        do {
          cell_value_setter((longlong *)model,(float *)(*(longlong *)(model + 0xb870) + lVar20),0,
                            unused,-1,flags);
          lVar20 = lVar20 + 17000;
          lVar7 = lVar7 + -1;
        } while (lVar7 != 0);
      }
      else if ((uVar5 < 0x1e) && ((0x28000120U >> (uVar5 & 0x1f) & 1) != 0)) {
        lVar7 = 0;
        lVar20 = 2;
        do {
          cell_value_setter((longlong *)model,(float *)(*(longlong *)(model + 0xb870) + lVar7),0,
                            unused,-1,flags);
          lVar7 = lVar7 + 17000;
          lVar20 = lVar20 + -1;
        } while (lVar20 != 0);
      }
      else if ((uVar5 < 0x29) && ((0x10090000410U >> ((longlong)(int)uVar5 & 0x3fU) & 1) != 0)) {
        lVar7 = 4;
        lVar20 = 0x21340;
        do {
          cell_value_setter((longlong *)model,(float *)(*(longlong *)(model + 0xb870) + lVar20),0,
                            unused,-1,flags);
          lVar20 = lVar20 + 17000;
          lVar7 = lVar7 + -1;
        } while (lVar7 != 0);
      }
      else if (uVar5 == 0xd) {
        lVar7 = 68000;
        lVar20 = 2;
        do {
          cell_value_setter((longlong *)model,(float *)(*(longlong *)(model + 0xb870) + lVar7),0,
                            unused,-1,flags);
          lVar7 = lVar7 + 17000;
          lVar20 = lVar20 + -1;
        } while (lVar20 != 0);
      }
      *(undefined4 *)(model + 0x2a454) = 1;
      *(undefined4 *)(model + 0x2a474) = 1;
      *(undefined4 *)(model + 0x2a494) = 1;
      *(undefined4 *)(model + 0x2a4b4) = 1;
      *(undefined4 *)(model + 0x2a4d4) = 1;
      *(undefined4 *)(model + 0x2a4f4) = 1;
      *(undefined4 *)(model + 0x2a514) = 1;
      *(undefined4 *)(model + 0x2a534) = 1;
      *(undefined4 *)(model + 0x2a554) = 1;
      *(undefined4 *)(model + 0x2a574) = 1;
      *(undefined4 *)(model + 0x2a594) = 1;
      *(undefined4 *)(model + 0x2a5b4) = 1;
      *(undefined4 *)(model + 0x2a5d4) = 1;
      *(undefined4 *)(model + 0x2a5f4) = 1;
      *(undefined4 *)(model + 0x2a614) = 1;
      *(undefined4 *)(model + 0x2a634) = 1;
      *(undefined4 *)(model + 0x2a654) = 1;
      *(undefined4 *)(model + 0x2a674) = 1;
      *(undefined4 *)(model + 0x2a694) = 1;
      *(undefined4 *)(model + 0x2a6b4) = 1;
      *(undefined4 *)(model + 0x2a6d4) = 1;
      *(undefined4 *)(model + 0x2a6f4) = 1;
      *(undefined4 *)(model + 0x2a714) = 1;
      *(undefined4 *)(model + 0x2a734) = 1;
      *(undefined4 *)(model + 0x2a754) = 1;
      *(undefined4 *)(model + 0x2a774) = 1;
      *(undefined4 *)(model + 0x2a794) = 1;
      *(undefined4 *)(model + 0x2a7b4) = 1;
      *(undefined4 *)(model + 0x2a7d4) = 1;
      *(undefined4 *)(model + 0x2a7f4) = 1;
      *(undefined4 *)(model + 0x2a814) = 1;
      if (selector != 2) goto LAB_140017660;
      goto LAB_14001766a;
    }
  }
  else {
    if (selector == 7) {
LAB_140016c27:
      uVar5 = 0x15;
      local_98 = 0x2f;
      goto LAB_140016c35;
    }
    if (selector == 8) goto LAB_140016c01;
LAB_140017660:
    if (selector == 8) {
LAB_14001766a:
      puVar13 = (uint *)(model + 0x1245c);
      lVar20 = 0x15;
      lVar7 = model + 0x2260;
      do {
        cell_value_setter((longlong *)model,(float *)(lVar7 + 0x12c00),(ulonglong)*puVar13,unused,-1
                          ,flags);
        puVar13 = puVar13 + 0x17;
        lVar7 = lVar7 + 200;
        lVar20 = lVar20 + -1;
      } while (lVar20 != 0);
      puVar13 = (uint *)(model + 0x114e8);
      lVar20 = 0x2b;
      lVar7 = model;
      do {
        cell_value_setter((longlong *)model,(float *)(lVar7 + 77000),(ulonglong)*puVar13,unused,-1,
                          flags);
        puVar13 = puVar13 + 0x17;
        lVar20 = lVar20 + -1;
        lVar7 = lVar7 + 200;
      } while (lVar20 != 0);
      uVar5 = 0;
      iVar14 = 0;
      if (0 < *(int *)(model + 0x15f98)) {
        iVar16 = 0x66;
        do {
          if (0x101 < uVar5) goto switchD_1400177bd_caseD_9;
          switch(*(undefined4 *)(model + 0x90)) {
          case 1:
          case 4:
          case 8:
          case 9:
          case 10:
          case 0xd:
          case 0xf:
          case 0x10:
          case 0x11:
          case 0x12:
          case 0x13:
          case 0x14:
          case 0x15:
          case 0x1c:
          case 0x1f:
          case 0x22:
          case 0x23:
          case 0x24:
          case 0x25:
          case 0x28:
          case 0x2c:
            bVar21 = uVar5 == 0;
            break;
          case 2:
          case 3:
          case 6:
          case 0x17:
          case 0x18:
          case 0x19:
          case 0x1a:
            bVar21 = uVar5 == 6;
            break;
          case 5:
          case 7:
          case 0x1b:
          case 0x1d:
          case 0x2b:
            bVar21 = uVar5 == 2;
            break;
          case 0xb:
            bVar21 = uVar5 == 0x1a;
            break;
          case 0xc:
            bVar21 = uVar5 == 0x12;
            break;
          default:
            goto switchD_140017750_caseD_e;
          case 0x1e:
          case 0x21:
          case 0x27:
            bVar21 = uVar5 == 0x80;
            break;
          case 0x20:
            bVar21 = uVar5 == 0x20;
            break;
          case 0x26:
            bVar21 = uVar5 == 4;
          }
          if (bVar21) {
            cell = (float *)(model + 0x13948);
            fVar24 = (float)(int)uVar5;
            goto LAB_1400178a2;
          }
switchD_140017750_caseD_e:
          switch(*(undefined4 *)(model + 0x90)) {
          case 1:
            if ((uVar5 & 0xfffffff7) != 0) goto switchD_1400177bd_caseD_9;
            goto LAB_14001781e;
          case 2:
          case 3:
          case 6:
          case 0x17:
          case 0x18:
          case 0x19:
          case 0x1a:
          case 0x24:
          case 0x25:
          case 0x26:
            bVar21 = uVar5 == 6;
            break;
          case 4:
          case 10:
          case 0x1c:
          case 0x1f:
          case 0x28:
            if ((uVar5 & 0xfffffff5) != 0) goto switchD_1400177bd_caseD_9;
            bVar21 = uVar5 == 2;
            goto LAB_140017818;
          case 5:
          case 7:
          case 0x1b:
          case 0x1d:
          case 0x2b:
            bVar21 = uVar5 == 2;
            break;
          case 8:
            bVar21 = uVar5 == 4;
            break;
          default:
            goto switchD_1400177bd_caseD_9;
          case 0xb:
            bVar21 = uVar5 == 0x1a;
            break;
          case 0xc:
            bVar21 = uVar5 == 0x12;
            break;
          case 0xd:
            if ((uVar5 & 0xfffffffb) == 0) goto LAB_14001781e;
            goto switchD_1400177bd_caseD_9;
          case 0xf:
          case 0x10:
          case 0x11:
          case 0x12:
          case 0x13:
          case 0x14:
          case 0x15:
            bVar21 = uVar5 == 0;
            break;
          case 0x22:
            bVar21 = uVar5 == 0x18;
            break;
          case 0x23:
            bVar21 = uVar5 == 0x28;
          }
          bVar21 = !bVar21;
LAB_140017818:
          if (!bVar21) {
LAB_14001781e:
            cell_value_setter((longlong *)model,
                              (float *)(((longlong)(iVar14 + 0x13) + 0x180) * 200 + model),
                              (ulonglong)(uint)(float)(int)uVar5,unused,-1,flags);
            if (iVar14 < 2) {
              iVar14 = iVar14 + 1;
            }
            cell_value_setter((longlong *)model,
                              (float *)((longlong)(iVar16 + -0x55) * 200 +
                                       *(longlong *)(model + 0xb880)),(ulonglong)(uint)fVar25,unused
                              ,-1,flags);
            cell = (float *)((longlong)iVar16 * 200 + *(longlong *)(model + 0xb880));
            fVar24 = fVar25;
LAB_1400178a2:
            cell_value_setter((longlong *)model,cell,(ulonglong)(uint)fVar24,unused,-1,flags);
          }
switchD_1400177bd_caseD_9:
          uVar5 = uVar5 + 1;
          iVar16 = iVar16 + 0x55;
        } while ((int)uVar5 < *(int *)(model + 0x15f98));
      }
    }
  }
  TVar9.property = 0;
  TVar9.element = 0;
  TVar9.group = 0;
  TVar9.kind = 0;
  TVar9.field = 0;
  TVar9.flags = 0;
  if (2 < selector - 4U) goto LAB_140017b97;
  if (selector == 5) {
    fVar24 = fVar25;
LAB_140017904:
    local_88 = TVar9;
    if (4 < selector) {
      iVar14 = 0;
      local_88.property = 0;
      local_88.element = 0;
      local_88.group = 2;
      local_88.kind = 0;
      local_88.field = 0;
      local_88.flags = 0;
      if (0 < *(int *)(model + 0x15f98)) {
        do {
          local_88.property = (word)iVar14;
          model_setter((longlong *)model,&local_88,uVar3,0,0);
          iVar14 = iVar14 + 2;
        } while (iVar14 < *(int *)(model + 0x15f98));
      }
    }
  }
  else {
    fVar24 = 0.0;
    if (selector != 4) goto LAB_140017904;
    fVar25 = 0.0;
    local_88 = TVar9;
  }
  local_88.group = 0;
  uVar5 = 0;
  if (0 < *(int *)(model + 90000)) {
    do {
      if ((fVar24 == 0.0) ||
         ((uVar5 != ((int)*(float *)(model + 85000) & 0xfffeU) &&
          (uVar5 != ((int)*(float *)(model + 0x14b40) & 0xfffeU))))) {
        local_88.property = (word)uVar5;
        model_setter((longlong *)model,&local_88,uVar3,0,0);
      }
      uVar5 = uVar5 + (fVar2 < fVar24) + 1;
    } while ((int)uVar5 < *(int *)(model + 90000));
  }
  local_88.group = 1;
  uVar17 = 0;
  uVar5 = (fVar2 < fVar25) + 1;
  if (0 < *(int *)(model + 0x15f94)) {
    do {
      local_88.property = (word)uVar17;
      bVar21 = true;
      if (uVar5 < 2) {
        uVar15 = uVar17 & 0xfffe;
        uVar3 = (ulonglong)(uint)(int)*(float *)(model + 0x13ad8);
        bVar21 = false;
        if (uVar15 != (int)*(float *)(model + 0x13d30)) {
          bVar21 = uVar15 != (int)*(float *)(model + 81000) &&
                   (uVar15 != (int)*(float *)(model + 0x13ba0) &&
                   (uVar15 != (int)*(float *)(model + 0x13ad8) &&
                   (uVar15 != (int)*(float *)(model + 0x13a10) &&
                   uVar15 != (int)*(float *)(model + 0x13948))));
        }
      }
      if (bVar21) {
        model_setter((longlong *)model,&local_88,uVar3,0,0);
      }
      uVar17 = uVar17 + uVar5;
    } while ((int)uVar17 < *(int *)(model + 0x15f94));
  }
  if (selector == 4) {
    uVar17 = 0;
    local_88.group = 2;
    if (0 < *(int *)(model + 0x15f98)) {
      do {
        local_88.property = (word)uVar17;
        bVar21 = true;
        if (uVar5 < 2) {
          uVar15 = uVar17 & 0xfffe;
          uVar3 = (ulonglong)(uint)(int)*(float *)(model + 0x13ad8);
          bVar21 = false;
          if (uVar15 != (int)*(float *)(model + 0x13d30)) {
            bVar21 = uVar15 != (int)*(float *)(model + 81000) &&
                     (uVar15 != (int)*(float *)(model + 0x13ba0) &&
                     (uVar15 != (int)*(float *)(model + 0x13ad8) &&
                     (uVar15 != (int)*(float *)(model + 0x13a10) &&
                     uVar15 != (int)*(float *)(model + 0x13948))));
          }
        }
        if (bVar21) {
          model_setter((longlong *)model,&local_88,uVar3,0,0);
        }
        uVar17 = uVar17 + uVar5;
      } while ((int)uVar17 < *(int *)(model + 0x15f98));
    }
  }
LAB_140017b97:
  if (family != 0) {
    iVar16 = (int)*(float *)(model + 0x13948);
    iVar14 = (int)*(float *)(model + 0x13a10);
    local_88.property = (short)iVar14;
    local_88.element = (short)((uint)iVar14 >> 0x10);
    if (family != 4) {
      iVar18 = 0;
      if (0 < *(int *)(model + 0x15f98) + 2) {
        do {
          iVar14 = *(int *)(model + 90000);
          iVar6 = 0;
          iVar11 = *(int *)(model + 0x15f94);
          if (0 < iVar14 + 1 + iVar11) {
            do {
              if (iVar6 < iVar14 + iVar11) {
                cell_value_setter((longlong *)model,
                                  (float *)((longlong)(((iVar14 + iVar11 + 1) * iVar18 + iVar6) * 3)
                                            * 200 + *(longlong *)(model + 0xb888)),
                                  (ulonglong)DAT_1401e6ff8,unused,-1,flags);
              }
              *(undefined **)
               ((longlong)
                (((*(int *)(model + 0x15f94) + *(int *)(model + 90000) + 1) * iVar18 + iVar6) * 3) *
                200 + 0xc0 + *(longlong *)(model + 0xb888)) = &DAT_1401e6fb0;
              iVar14 = *(int *)(model + 0x15f94) + *(int *)(model + 90000);
              if (iVar6 < iVar14) {
                cell_value_setter((longlong *)model,
                                  (float *)((longlong)(((iVar14 + 1) * iVar18 + iVar6) * 3 + 1) *
                                            200 + *(longlong *)(model + 0xb888)),
                                  (ulonglong)DAT_1401e7054,unused,-1,flags);
              }
              *(undefined **)
               ((longlong)
                (((*(int *)(model + 0x15f94) + *(int *)(model + 90000) + 1) * iVar18 + iVar6) * 3) *
                200 + 0x188 + *(longlong *)(model + 0xb888)) = &DAT_1401e700c;
              iVar14 = *(int *)(model + 0x15f94) + *(int *)(model + 90000);
              if (iVar6 < iVar14) {
                cell_value_setter((longlong *)model,
                                  (float *)((longlong)(((iVar14 + 1) * iVar18 + iVar6) * 3 + 2) *
                                            200 + *(longlong *)(model + 0xb888)),
                                  (ulonglong)DAT_1401e70b0,unused,-1,flags);
              }
              iVar14 = (*(int *)(model + 0x15f94) + *(int *)(model + 90000) + 1) * iVar18 + iVar6;
              iVar6 = iVar6 + 1;
              *(undefined **)((longlong)(iVar14 * 3) * 200 + 0x250 + *(longlong *)(model + 0xb888))
                   = &DAT_1401e7068;
              iVar14 = *(int *)(model + 90000);
              iVar11 = *(int *)(model + 0x15f94);
            } while (iVar6 < iVar14 + 1 + iVar11);
          }
          iVar18 = iVar18 + 1;
        } while (iVar18 < *(int *)(model + 0x15f98) + 2);
        iVar14 = local_88._0_4_;
      }
      iVar18 = 9;
      if (0 < *(int *)(model + 90000)) {
        iVar6 = 9;
        iVar11 = 0;
        do {
          cell_value_setter((longlong *)model,
                            (float *)((longlong)iVar6 * 200 + *(longlong *)(model + 0xb870)),
                            (ulonglong)*(uint *)(model + 0xbc24),unused,-1,flags);
          iVar11 = iVar11 + 1;
          iVar6 = iVar6 + 0x55;
        } while (iVar11 < *(int *)(model + 90000));
      }
      iVar11 = 0;
      if (0 < *(int *)(model + 0x15f94)) {
        do {
          cell_value_setter((longlong *)model,
                            (float *)((longlong)iVar18 * 200 + *(longlong *)(model + 0xb878)),
                            (ulonglong)*(uint *)(model + 0xdab0),unused,-1,flags);
          iVar11 = iVar11 + 1;
          iVar18 = iVar18 + 0x55;
        } while (iVar11 < *(int *)(model + 0x15f94));
      }
      if (((family - 2U & 0xfffffffc) == 0) && (family != 4)) {
        iVar18 = *(int *)(model + 0x15f98);
        uVar5 = 2;
        if (2 < iVar18 + 2) {
          iVar11 = 0;
          local_88 = (TmWireRecord_conflict)((ulonglong)local_88 & 0xffffffff00000000);
          do {
            if ((((iVar11 < 0) || (uVar17 = uVar5 - 2 & 0xfffe, iVar18 <= (int)uVar17)) ||
                (fVar2 < *(float *)((ulonglong)(uVar17 * 0x55) * 200 + *(longlong *)(model + 0xb880)
                                   ))) && ((uVar5 & 1) == 0)) {
              iVar11 = *(int *)(model + 0x15f94);
              iVar19 = 0;
              iVar6 = *(int *)(model + 90000);
              if (0 < iVar11 + iVar6) {
                do {
                  if ((iVar6 + uVar5 + -2 == iVar19) || (iVar6 + uVar5 + -1 == iVar19)) {
                    if ((uVar5 - 2 == iVar14) || (uVar5 - 1 == iVar14)) {
                      cell_value_setter((longlong *)model,
                                        (float *)((longlong)
                                                  (int)(((iVar11 + 1 + iVar6) * uVar5 + iVar6 +
                                                        iVar16) * 3) * 200 +
                                                 *(longlong *)(model + 0xb888)),0,unused,-1,flags);
                      iVar18 = (*(int *)(model + 0x15f94) + 1 + *(int *)(model + 90000)) * uVar5 +
                               *(int *)(model + 90000) + 1 + iVar16;
                    }
                    else {
                      iVar18 = (iVar6 + 1 + iVar11) * uVar5 + iVar19;
                    }
                    cell_value_setter((longlong *)model,
                                      (float *)((longlong)(iVar18 * 3) * 200 +
                                               *(longlong *)(model + 0xb888)),0,unused,-1,flags);
                  }
                  if ((((*(int *)(model + 90000) <= iVar19) && (2 < family)) &&
                      ((uVar5 - 2 == iVar16 || (uVar5 - 2 == iVar14)))) &&
                     (((*(uint *)(model + 0xf68f0) & 0x400) == 0 || (family == 3)))) {
                    cell_value_setter((longlong *)model,
                                      (float *)((longlong)
                                                (int)(((*(int *)(model + 90000) +
                                                       *(int *)(model + 0x15f94) + 1) * uVar5 +
                                                      iVar19) * 3) * 200 +
                                               *(longlong *)(model + 0xb888)),0,unused,-1,flags);
                  }
                  iVar11 = *(int *)(model + 0x15f94);
                  iVar19 = iVar19 + 1;
                  iVar6 = *(int *)(model + 90000);
                } while (iVar19 < iVar11 + iVar6);
                iVar18 = *(int *)(model + 0x15f98);
              }
            }
            if (((-1 < (int)(uVar5 - 2)) && (uVar17 = uVar5 - 2 & 0xfffe, (int)uVar17 < iVar18)) &&
               (*(float *)((ulonglong)(uVar17 * 0x55) * 200 + *(longlong *)(model + 0xb880)) <=
                fVar2)) {
              iVar18 = *(int *)(model + 0x15f94);
              iVar11 = *(int *)(model + 90000);
              uVar17 = 0;
              if (0 < iVar18 + iVar11) {
                do {
                  if ((int)uVar17 < 0) {
LAB_140018134:
                    iVar6 = (uVar5 & 0xfffe) + iVar11;
                    if (iVar6 - 2U != uVar17) {
                      uVar15 = iVar6 - 1;
                      goto LAB_140018143;
                    }
LAB_140018148:
                    cell_value_setter((longlong *)model,
                                      (float *)((longlong)
                                                (int)(((iVar11 + 1 + iVar18) * uVar5 + uVar17) * 3)
                                                * 200 + *(longlong *)(model + 0xb888)),0,unused,-1,
                                      flags);
                  }
                  else {
                    uVar15 = uVar17 & 0xfffe;
                    if ((int)uVar15 < iVar11) {
                      uVar3 = (ulonglong)(uVar15 * 0x55);
                      lVar7 = *(longlong *)(model + 0xb870);
                    }
                    else {
                      if (iVar18 <= (int)(uVar15 - iVar11)) goto LAB_140018134;
                      uVar3 = (ulonglong)(int)((uVar15 - iVar11) * 0x55);
                      lVar7 = *(longlong *)(model + 0xb878);
                    }
                    if (fVar2 < *(float *)(uVar3 * 200 + lVar7)) goto LAB_140018134;
                    uVar15 = (uVar5 - 2) + iVar11;
LAB_140018143:
                    if (uVar15 == uVar17) goto LAB_140018148;
                  }
                  iVar18 = *(int *)(model + 0x15f94);
                  uVar17 = uVar17 + 1;
                  iVar11 = *(int *)(model + 90000);
                } while ((int)uVar17 < iVar18 + iVar11);
              }
            }
            uVar5 = uVar5 + 1;
            iVar18 = *(int *)(model + 0x15f98);
            iVar11 = local_88._0_4_ + 1;
            local_88._0_4_ = iVar11;
          } while ((int)uVar5 < iVar18 + 2);
        }
      }
    }
    iVar18 = 0;
    if (0 < *(int *)(model + 90000) + *(int *)(model + 0x15f94)) {
      do {
        cell_helper_a(model,iVar18,0,0xffffffff);
        iVar18 = iVar18 + 1;
      } while (iVar18 < *(int *)(model + 90000) + *(int *)(model + 0x15f94));
    }
    if ((family - 4U < 2) || (selector == 3)) {
      if (2 < *(int *)(model + 0x15f98) + 2) {
        iVar18 = 2;
        do {
          cell_value_setter((longlong *)model,
                            (float *)((longlong)
                                      (((*(int *)(model + 90000) + 1 + *(int *)(model + 0x15f94)) *
                                        iVar18 + *(int *)(model + 0x15f94) + *(int *)(model + 90000)
                                       ) * 3) * 200 + *(longlong *)(model + 0xb888)),0,unused,-1,
                            flags);
          cell_value_setter((longlong *)model,
                            (float *)((longlong)
                                      (((*(int *)(model + 90000) + 1 + *(int *)(model + 0x15f94)) *
                                        iVar18 + *(int *)(model + 0x15f94) + *(int *)(model + 90000)
                                       ) * 3 + 1) * 200 + *(longlong *)(model + 0xb888)),0,unused,-1
                            ,flags);
          iVar18 = iVar18 + 1;
        } while (iVar18 < *(int *)(model + 0x15f98) + 2);
      }
      uVar5 = DAT_1401cb100;
      if (selector != 3) {
        if (-1 < iVar16) {
          iVar18 = (*(int *)(model + 0x15f94) + *(int *)(model + 90000)) * 3;
          cell_value_setter((longlong *)model,
                            (float *)((longlong)((iVar16 + 2) * (iVar18 + 3) + iVar18) * 200 +
                                     *(longlong *)(model + 0xb888)),(ulonglong)DAT_1401cb100,unused,
                            -1,flags);
          iVar18 = (*(int *)(model + 0x15f94) + *(int *)(model + 90000)) * 3;
          cell_value_setter((longlong *)model,
                            (float *)((longlong)((iVar16 + 3) * (iVar18 + 3) + iVar18) * 200 +
                                     *(longlong *)(model + 0xb888)),(ulonglong)uVar5,unused,-1,flags
                           );
        }
        if (-1 < iVar14) {
          iVar16 = (*(int *)(model + 0x15f94) + *(int *)(model + 90000)) * 3;
          cell_value_setter((longlong *)model,
                            (float *)((longlong)((iVar14 + 2) * (iVar16 + 3) + iVar16) * 200 +
                                     *(longlong *)(model + 0xb888)),(ulonglong)uVar5,unused,-1,flags
                           );
          iVar16 = (*(int *)(model + 0x15f94) + *(int *)(model + 90000)) * 3;
          cell_value_setter((longlong *)model,
                            (float *)((longlong)((iVar14 + 3) * (iVar16 + 3) + iVar16) * 200 +
                                     *(longlong *)(model + 0xb888)),(ulonglong)uVar5,unused,-1,flags
                           );
        }
        uVar5 = DAT_1401cb110;
        iVar14 = (int)*(float *)(model + 0x13ad8);
        if (-1 < iVar14) {
          iVar16 = (*(int *)(model + 0x15f94) + *(int *)(model + 90000)) * 3;
          cell_value_setter((longlong *)model,
                            (float *)((longlong)((iVar14 + 2) * (iVar16 + 3) + iVar16) * 200 +
                                     *(longlong *)(model + 0xb888)),(ulonglong)DAT_1401cb110,unused,
                            -1,flags);
          iVar16 = (*(int *)(model + 0x15f94) + *(int *)(model + 90000)) * 3;
          cell_value_setter((longlong *)model,
                            (float *)((longlong)((iVar14 + 3) * (iVar16 + 3) + iVar16) * 200 +
                                     *(longlong *)(model + 0xb888)),(ulonglong)uVar5,unused,-1,flags
                           );
        }
        iVar14 = (int)*(float *)(model + 0x13ba0);
        if (-1 < iVar14) {
          iVar16 = (*(int *)(model + 0x15f94) + *(int *)(model + 90000)) * 3;
          cell_value_setter((longlong *)model,
                            (float *)((longlong)((iVar16 + 3) * (iVar14 + 2) + iVar16) * 200 +
                                     *(longlong *)(model + 0xb888)),(ulonglong)uVar5,unused,-1,flags
                           );
          iVar16 = (*(int *)(model + 0x15f94) + *(int *)(model + 90000)) * 3;
          cell_value_setter((longlong *)model,
                            (float *)((longlong)((iVar16 + 3) * (iVar14 + 3) + iVar16) * 200 +
                                     *(longlong *)(model + 0xb888)),(ulonglong)uVar5,unused,-1,flags
                           );
        }
        iVar14 = (int)*(float *)(model + 81000);
        if (-1 < iVar14) {
          iVar16 = (*(int *)(model + 0x15f94) + *(int *)(model + 90000)) * 3;
          cell_value_setter((longlong *)model,
                            (float *)((longlong)((iVar16 + 3) * (iVar14 + 2) + iVar16) * 200 +
                                     *(longlong *)(model + 0xb888)),(ulonglong)uVar5,unused,-1,flags
                           );
          iVar16 = (*(int *)(model + 0x15f94) + *(int *)(model + 90000)) * 3;
          cell_value_setter((longlong *)model,
                            (float *)((longlong)((iVar16 + 3) * (iVar14 + 3) + iVar16) * 200 +
                                     *(longlong *)(model + 0xb888)),(ulonglong)uVar5,unused,-1,flags
                           );
        }
        iVar14 = (int)*(float *)(model + 0x13d30);
        if (-1 < iVar14) {
          iVar16 = (*(int *)(model + 0x15f94) + *(int *)(model + 90000)) * 3;
          cell_value_setter((longlong *)model,
                            (float *)((longlong)((iVar16 + 3) * (iVar14 + 2) + iVar16) * 200 +
                                     *(longlong *)(model + 0xb888)),(ulonglong)uVar5,unused,-1,flags
                           );
          iVar16 = (*(int *)(model + 0x15f94) + *(int *)(model + 90000)) * 3;
          cell_value_setter((longlong *)model,
                            (float *)((longlong)((iVar16 + 3) * (iVar14 + 3) + iVar16) * 200 +
                                     *(longlong *)(model + 0xb888)),(ulonglong)uVar5,unused,-1,flags
                           );
        }
      }
    }
  }
  if (flags != 0) {
    iVar14 = 0;
    if (0 < *(int *)(model + 90000)) {
      iVar16 = 0;
      do {
        iVar18 = 0;
        do {
          lVar7 = (longlong)(iVar16 + iVar18) * 200;
          *(undefined4 *)(lVar7 + 0xb8 + *(longlong *)(model + 0xb870)) = 0;
          if (iVar18 == 0xf) {
            puVar13 = (uint *)(*(longlong *)(model + 0xb870) + 0xb8 + lVar7);
            *puVar13 = *puVar13 | 1;
          }
          iVar18 = iVar18 + 1;
          *(undefined4 *)(*(longlong *)(model + 0xb870) + 4 + lVar7) =
               *(undefined4 *)(*(longlong *)(model + 0xb870) + lVar7);
          *(undefined4 *)(*(longlong *)(model + 0xb870) + 8 + lVar7) =
               *(undefined4 *)(*(longlong *)(model + 0xb870) + lVar7);
          *(undefined4 *)(*(longlong *)(model + 0xb870) + 0xc + lVar7) =
               *(undefined4 *)(*(longlong *)(model + 0xb870) + lVar7);
          *(undefined4 *)(*(longlong *)(model + 0xb870) + 0x10 + lVar7) =
               *(undefined4 *)(*(longlong *)(model + 0xb870) + lVar7);
          *(undefined4 *)(*(longlong *)(model + 0xb870) + 0x14 + lVar7) =
               *(undefined4 *)(*(longlong *)(model + 0xb870) + lVar7);
          *(undefined4 *)(*(longlong *)(model + 0xb870) + 0x18 + lVar7) =
               *(undefined4 *)(*(longlong *)(model + 0xb870) + lVar7);
          *(undefined4 *)(*(longlong *)(model + 0xb870) + 0x1c + lVar7) =
               *(undefined4 *)(*(longlong *)(model + 0xb870) + lVar7);
          *(undefined4 *)(*(longlong *)(model + 0xb870) + 0x20 + lVar7) =
               *(undefined4 *)(*(longlong *)(model + 0xb870) + lVar7);
        } while (iVar18 < 0x33);
        iVar14 = iVar14 + 1;
        iVar16 = iVar16 + 0x55;
      } while (iVar14 < *(int *)(model + 90000));
    }
    iVar14 = 0;
    if (0 < *(int *)(model + 0x15f94)) {
      iVar16 = 0;
      do {
        lVar20 = 0x33;
        lVar7 = (longlong)iVar16 * 200;
        do {
          *(undefined4 *)(lVar7 + 0xb8 + *(longlong *)(model + 0xb878)) = 0;
          *(undefined4 *)(lVar7 + 4 + *(longlong *)(model + 0xb878)) =
               *(undefined4 *)(lVar7 + *(longlong *)(model + 0xb878));
          *(undefined4 *)(lVar7 + 8 + *(longlong *)(model + 0xb878)) =
               *(undefined4 *)(lVar7 + *(longlong *)(model + 0xb878));
          *(undefined4 *)(lVar7 + 0xc + *(longlong *)(model + 0xb878)) =
               *(undefined4 *)(lVar7 + *(longlong *)(model + 0xb878));
          *(undefined4 *)(lVar7 + 0x10 + *(longlong *)(model + 0xb878)) =
               *(undefined4 *)(lVar7 + *(longlong *)(model + 0xb878));
          *(undefined4 *)(lVar7 + 0x14 + *(longlong *)(model + 0xb878)) =
               *(undefined4 *)(lVar7 + *(longlong *)(model + 0xb878));
          *(undefined4 *)(lVar7 + 0x18 + *(longlong *)(model + 0xb878)) =
               *(undefined4 *)(lVar7 + *(longlong *)(model + 0xb878));
          *(undefined4 *)(lVar7 + 0x1c + *(longlong *)(model + 0xb878)) =
               *(undefined4 *)(lVar7 + *(longlong *)(model + 0xb878));
          *(undefined4 *)(lVar7 + 0x20 + *(longlong *)(model + 0xb878)) =
               *(undefined4 *)(lVar7 + *(longlong *)(model + 0xb878));
          lVar20 = lVar20 + -1;
          lVar7 = lVar7 + 200;
        } while (lVar20 != 0);
        iVar14 = iVar14 + 1;
        iVar16 = iVar16 + 0x55;
      } while (iVar14 < *(int *)(model + 0x15f94));
    }
    iVar14 = *(int *)(model + 0x15f98);
    iVar16 = 0;
    if (0 < iVar14) {
      iVar18 = 0;
      do {
        iVar14 = 0;
        do {
          lVar7 = (longlong)(iVar18 + iVar14) * 200;
          *(undefined4 *)(lVar7 + 0xb8 + *(longlong *)(model + 0xb880)) = 0;
          if (iVar14 == 0xf) {
            puVar13 = (uint *)(lVar7 + 0xb8 + *(longlong *)(model + 0xb880));
            *puVar13 = *puVar13 | 1;
          }
          iVar14 = iVar14 + 1;
          *(undefined4 *)(lVar7 + 4 + *(longlong *)(model + 0xb880)) =
               *(undefined4 *)(lVar7 + *(longlong *)(model + 0xb880));
          *(undefined4 *)(lVar7 + 8 + *(longlong *)(model + 0xb880)) =
               *(undefined4 *)(lVar7 + *(longlong *)(model + 0xb880));
          *(undefined4 *)(lVar7 + 0xc + *(longlong *)(model + 0xb880)) =
               *(undefined4 *)(lVar7 + *(longlong *)(model + 0xb880));
          *(undefined4 *)(lVar7 + 0x10 + *(longlong *)(model + 0xb880)) =
               *(undefined4 *)(lVar7 + *(longlong *)(model + 0xb880));
          *(undefined4 *)(lVar7 + 0x14 + *(longlong *)(model + 0xb880)) =
               *(undefined4 *)(lVar7 + *(longlong *)(model + 0xb880));
          *(undefined4 *)(lVar7 + 0x18 + *(longlong *)(model + 0xb880)) =
               *(undefined4 *)(lVar7 + *(longlong *)(model + 0xb880));
          *(undefined4 *)(lVar7 + 0x1c + *(longlong *)(model + 0xb880)) =
               *(undefined4 *)(lVar7 + *(longlong *)(model + 0xb880));
          *(undefined4 *)(lVar7 + 0x20 + *(longlong *)(model + 0xb880)) =
               *(undefined4 *)(lVar7 + *(longlong *)(model + 0xb880));
        } while (iVar14 < 0x55);
        iVar14 = *(int *)(model + 0x15f98);
        iVar16 = iVar16 + 1;
        iVar18 = iVar18 + 0x55;
      } while (iVar16 < iVar14);
    }
    iVar16 = 0;
    if (0 < iVar14 + 2) {
      do {
        iVar14 = 0;
        if (0 < *(int *)(model + 90000) + 1 + *(int *)(model + 0x15f94)) {
          do {
            iVar18 = 0;
            do {
              lVar7 = (longlong)
                      (iVar18 + ((*(int *)(model + 0x15f94) + *(int *)(model + 90000) + 1) * iVar16
                                + iVar14) * 3) * 200;
              *(undefined4 *)(lVar7 + 4 + *(longlong *)(model + 0xb888)) =
                   *(undefined4 *)(lVar7 + *(longlong *)(model + 0xb888));
              lVar7 = (longlong)
                      (iVar18 + ((*(int *)(model + 0x15f94) + *(int *)(model + 90000) + 1) * iVar16
                                + iVar14) * 3) * 200;
              *(undefined4 *)(lVar7 + 8 + *(longlong *)(model + 0xb888)) =
                   *(undefined4 *)(lVar7 + *(longlong *)(model + 0xb888));
              lVar7 = (longlong)
                      (iVar18 + ((*(int *)(model + 0x15f94) + *(int *)(model + 90000) + 1) * iVar16
                                + iVar14) * 3) * 200;
              *(undefined4 *)(lVar7 + 0xc + *(longlong *)(model + 0xb888)) =
                   *(undefined4 *)(lVar7 + *(longlong *)(model + 0xb888));
              lVar7 = (longlong)
                      (iVar18 + ((*(int *)(model + 0x15f94) + *(int *)(model + 90000) + 1) * iVar16
                                + iVar14) * 3) * 200;
              *(undefined4 *)(lVar7 + 0x10 + *(longlong *)(model + 0xb888)) =
                   *(undefined4 *)(lVar7 + *(longlong *)(model + 0xb888));
              lVar7 = (longlong)
                      (iVar18 + ((*(int *)(model + 0x15f94) + *(int *)(model + 90000) + 1) * iVar16
                                + iVar14) * 3) * 200;
              *(undefined4 *)(lVar7 + 0x14 + *(longlong *)(model + 0xb888)) =
                   *(undefined4 *)(lVar7 + *(longlong *)(model + 0xb888));
              lVar7 = (longlong)
                      (iVar18 + ((*(int *)(model + 0x15f94) + *(int *)(model + 90000) + 1) * iVar16
                                + iVar14) * 3) * 200;
              *(undefined4 *)(lVar7 + 0x18 + *(longlong *)(model + 0xb888)) =
                   *(undefined4 *)(lVar7 + *(longlong *)(model + 0xb888));
              lVar7 = (longlong)
                      (iVar18 + ((*(int *)(model + 0x15f94) + *(int *)(model + 90000) + 1) * iVar16
                                + iVar14) * 3) * 200;
              *(undefined4 *)(lVar7 + 0x1c + *(longlong *)(model + 0xb888)) =
                   *(undefined4 *)(lVar7 + *(longlong *)(model + 0xb888));
              iVar11 = iVar18 + ((*(int *)(model + 0x15f94) + *(int *)(model + 90000) + 1) * iVar16
                                + iVar14) * 3;
              iVar18 = iVar18 + 1;
              lVar7 = (longlong)iVar11 * 200;
              *(undefined4 *)(lVar7 + 0x20 + *(longlong *)(model + 0xb888)) =
                   *(undefined4 *)(lVar7 + *(longlong *)(model + 0xb888));
            } while (iVar18 < 3);
            iVar14 = iVar14 + 1;
          } while (iVar14 < *(int *)(model + 90000) + 1 + *(int *)(model + 0x15f94));
        }
        iVar16 = iVar16 + 1;
      } while (iVar16 < *(int *)(model + 0x15f98) + 2);
    }
    lVar4 = 0x42;
    lVar7 = model;
    lVar10 = 0;
    lVar20 = model;
    do {
      *(undefined4 *)(lVar7 + 0x12c04) = *(undefined4 *)(lVar10 + 0x12c00 + model);
      lVar7 = lVar7 + 200;
      *(undefined4 *)(lVar20 + 0x12c08) = *(undefined4 *)(lVar10 + 0x12c00 + model);
      lVar20 = lVar20 + 200;
      *(undefined4 *)(lVar10 + 0x12c0c + model) = *(undefined4 *)(lVar10 + 0x12c00 + model);
      *(undefined4 *)(lVar10 + 0x12c10 + model) = *(undefined4 *)(lVar10 + 0x12c00 + model);
      *(undefined4 *)(lVar10 + 0x12c14 + model) = *(undefined4 *)(lVar10 + 0x12c00 + model);
      *(undefined4 *)(lVar10 + 0x12c18 + model) = *(undefined4 *)(lVar10 + 0x12c00 + model);
      *(undefined4 *)(lVar10 + 0x12c1c + model) = *(undefined4 *)(lVar10 + 0x12c00 + model);
      *(undefined4 *)(lVar10 + 0x12c20 + model) = *(undefined4 *)(lVar10 + 0x12c00 + model);
      lVar4 = lVar4 + -1;
      lVar10 = lVar10 + 200;
    } while (lVar4 != 0);
  }
  FUN_140009d10(model,0);
  rebuild_destination_groups(model);
  return 1;
switchD_14001703e_caseD_24:
  goto LAB_1400171f9;
switchD_14001703e_caseD_1f:
  if (0xe < uVar1) {
    bVar21 = true;
  }
switchD_14001703e_caseD_1c:
  if (0x2e < uVar1) {
    bVar21 = true;
  }
LAB_1400171f9:
  if (bVar21) {
LAB_140017202:
    cell_value_setter((longlong *)model,
                      (float *)((longlong)(local_a8 + 0x34) * 200 + *(longlong *)(model + 0xb880)),
                      (ulonglong)*(uint *)(model + 0x108b0),unused,-1,flags);
    puVar13 = (uint *)(model + 0x1090c);
    iVar14 = local_88._0_4_ + 0x35;
    lVar7 = 0x20;
    do {
      cell_value_setter((longlong *)model,
                        (float *)((longlong)iVar14 * 200 + *(longlong *)(model + 0xb880)),
                        (ulonglong)*puVar13,unused,-1,flags);
      iVar14 = iVar14 + 1;
      puVar13 = puVar13 + 0x17;
      lVar7 = lVar7 + -1;
    } while (lVar7 != 0);
    cell_value_setter((longlong *)model,
                      (float *)((longlong)(int)(uVar17 * 0x55 + 5) * 200 +
                               *(longlong *)(model + 0xb880)),(ulonglong)*(uint *)(model + 0xf7cc),
                      unused,-1,flags);
  }
switchD_14001703e_caseD_3:
  iVar14 = uVar17 * 0x55;
  cell_value_setter((longlong *)model,
                    (float *)((longlong)(iVar14 + 3) * 200 + *(longlong *)(model + 0xb880)),
                    (ulonglong)*(uint *)(model + 0xf714),unused,-1,flags);
  cell_value_setter((longlong *)model,
                    (float *)((longlong)(iVar14 + 7) * 200 + *(longlong *)(model + 0xb880)),
                    (ulonglong)*(uint *)(model + 0xf884),unused,-1,flags);
  cell_value_setter((longlong *)model,
                    (float *)((longlong)(iVar14 + 0x34) * 200 + *(longlong *)(model + 0xb880)),
                    (ulonglong)*(uint *)(model + 0x108b0),unused,-1,flags);
  if (selector == 3) {
    cell_value_setter((longlong *)model,
                      (float *)((longlong)(iVar14 + 0xc) * 200 + *(longlong *)(model + 0xb880)),
                      (ulonglong)*(uint *)(model + 0xfa50),unused,-1,flags);
  }
  uVar17 = uVar17 + 1;
  local_88._0_4_ = local_88._0_4_ + 0x55;
  local_a8 = local_a8 + 0x55;
  if (*(int *)(model + 0x15f98) <= (int)uVar17) goto LAB_1400173c6;
  goto LAB_140016f60;
}


